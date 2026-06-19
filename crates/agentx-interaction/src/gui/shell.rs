//! AgentX 桌面 shell 主循环（Linux-only · 批次3 首配完整交互 + 对话主入口双模）
//!
//! 批次3 目标：把 DrmBackend + VelloRenderer + InputBackend + FirstbootState
//! 聚合成「用户能用鼠标键盘真操作完成首配三步表单」的 AgentXGuiShell。
//!
//! 核心设计：
//!   1. firstboot_layout() 每帧计算一次布局 → 同时驱动 draw 和 hit-test（坐标同源）。
//!   2. 左键 PointerButton → hit_test(cursor_x, cursor_y) → FirstbootEvent → apply()。
//!   3. 键盘 → keycode_to_char(key) → 焦点字段 TextInput → apply()（含 Tab/Enter/Esc）。
//!   4. calloop 三 fd：DRM card / libinput / libseat（复用 drm-input-demo 验证过的结构）。
//!   5. 双模 v1：首配完成 2s 后不再退出，切入对话主入口（AppMode::Firstboot →
//!      Conversation）；对话模式输入路由到 ConversationState，Esc = 退出 shell。
//!
//! drop 顺序（AppData 字段声明序）：drm → renderer → input → session
//! input 先于 session drop，close_restricted 解引用时 session 仍存活（与 2C 一致）。

use super::{GuiError, GuiResult, GuiShell};
use super::conversation::{ConversationEvent, ConversationState, PendingApprovalView};
use super::conversation_ui::{
    approval_layout, build_conversation_scene, conversation_layout, ConvHitElement,
};
use super::dashboard::DashboardState;
use super::dashboard_ui::{build_dashboard_scene, dashboard_layout, DashboardHitElement};
use super::firstboot::{FieldId, FirstbootEvent, FirstbootState, FirstbootStep};
use super::firstboot_ui::{
    build_firstboot_scene_with_layout, firstboot_layout, HitElement, FirstbootLayout,
};
use super::installer::{DiskInfo, InstallerEvent, InstallerState, InstallerStep};
use super::installer_ui::{build_installer_scene, installer_layout, InstallerHitElement};
use super::drm_backend::DrmBackend;
use super::input::{InputBackend, InputEvent};
use super::render::{ShellState, VelloRenderer};
use super::session::GuiSession;
use super::text::TextRenderer;

use vello::{kurbo::{Affine, Rect}, peniko::{Color, Fill}, Scene};

use calloop::generic::Generic;
use calloop::{EventLoop, Interest, Mode, PostAction};
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

// ─── 装盘进度桥（cli 层后台线程 → shell 事件循环）────────────────────────────

/// 装盘进度消息（P0-1 DiskInstaller 回调 → cli 桥 → 本结构 → InstallerEvent::ProgressTick）。
///
/// cli 层在后台线程跑 `DiskInstaller::install`，每个 progress 回调 send 一条本结构进 channel；
/// shell 每个 DRM flip tick 从 `Receiver` drain 全部待处理消息，转成 `ProgressTick` 推状态机。
/// `done=true` 表示安装线程已结束（成功 percent=100 / 失败 failed=true）。
#[derive(Debug, Clone)]
pub struct InstallProgress {
    pub percent: f32,
    pub stage: String,
    pub done: bool,
    pub failed: bool,
}

/// 装盘启动闭包：给定所选磁盘 index + 高级选项 → 返回进度 `Receiver`。
///
/// 由 cli 层提供（cli 同时依赖 product-agentx 与 agentx-interaction，在此桥接 DiskInstaller，
/// agentx-interaction 不直接依赖 product-agentx，避免循环依赖）。闭包内部 spawn 后台写盘线程。
/// 第二参数 `InstallerAdvanced`（D-1..D-9 高级选项·GUI 收集）由 cli 桥映射成
/// product_agentx::install_disk::InstallOptions 传给 DiskInstaller。
pub type InstallLauncher =
    Box<dyn FnMut(usize, super::installer::InstallerAdvanced) -> Receiver<InstallProgress>>;

/// Complete 步重启闭包（cli 层提供·dry-run/非 root 降级）。
pub type RebootHook = Box<dyn FnMut()>;

/// 对话回复请求（shell → cli 桥）：新消息 / 批准 / 拒绝挂起的高风险动作。
///
/// T0p2：批准闭环——guarded 模式下 runtime 把高风险动作挂起回报 GUI，机主点
/// 【批准】/【拒绝】后，shell 用 `Approve`/`Reject` 再次驱动回复桥，runtime 据此真执行/拒绝。
#[derive(Debug, Clone)]
pub enum ReplyRequest {
    /// 新一轮用户文本（普通对话提交）+ 本轮之前的对话历史（多轮记忆·防失忆）。
    /// history: 每条 (is_user, text)·按时间顺序·true=用户/false=agent。
    Fresh {
        text: String,
        history: Vec<(bool, String)>,
    },
    /// 批准挂起的高风险动作（tool + 完整参数 JSON·runtime 比对「执行的必须是当初那一个」）。
    Approve { tool: String, args_json: String },
    /// 拒绝挂起的高风险动作（runtime 回灌拒绝结果给模型继续对话，绝不执行）。
    Reject { tool: String },
}

/// 对话回复结果（cli 桥 → shell）：回复文本 + 可选待批准动作。
///
/// `pending` 为 Some 时，shell 渲染批准卡片等机主批准；为 None 时是正常回复，入列 Agent 消息。
#[derive(Debug, Clone)]
pub struct ReplyResult {
    pub text: String,
    pub pending: Option<PendingApprovalView>,
}

/// P0-4 / T0p2 对话真回复桥（cli 层后台线程 → shell 事件循环）。
///
/// 给定 `ReplyRequest`（新消息 / 批准 / 拒绝）→ 返回 `Receiver<ReplyResult>`。cli 层闭包内部
/// spawn 后台线程，用 tokio runtime `block_on` 调 product-agentx `RuntimeShell::reply_once_ex`
/// （15-20s LLM 调用不阻塞 GUI），结果 send 进 channel；shell 每帧 drain。
/// agentx-interaction 不依赖 product-agentx，桥接在 cli 层（延续 P0-2 InstallLauncher 方案）。
pub type ReplyHook = Box<dyn FnMut(ReplyRequest) -> Receiver<ReplyResult>>;

/// P0-3 firstboot 完成桥（cli 层 → shell 事件循环）。
///
/// firstboot 三步配完（step==Done）切到 Conversation **之前**调用：把 GUI 收集到的
/// `FirstbootState` 真落系统（网络 / LLM / 身份）。cli 层闭包内部把 `FirstbootState` 转成
/// product-agentx `FirstbootApplyInput` 后调 `FirstbootApplier::apply_all`（后台/同步），
/// 结果先只 log / 最简提示，不阻塞模式切换。参数为收集到的首配状态。
pub type FirstbootDoneHook = Box<dyn FnMut(&FirstbootState)>;

/// 系统健康一屏数据采集桥（cli 层 → shell）。
///
/// 进入 dashboard 时（以及每隔一段时间刷新时）调用一次，返回最新 `DashboardState`
/// （/proc 资源 + statvfs 磁盘 + EvidenceStore 最近动作 + runtime 状态）。采集是
/// 系统只读探针（快·非 LLM），直接同步返回，不走后台线程。cli 层闭包内部把
/// product-agentx 的 `dashboard_probe::collect()` 结果转成本数据模型。None = 不接线
/// （仅 UI 演示·dashboard 展示「未知」占位）。
pub type DashboardHook = Box<dyn FnMut() -> DashboardState>;

/// Wi-Fi 扫描桥（cli 层 → shell）。
///
/// 用户在首配网络步选中「Wi-Fi」模式时调用：cli 层闭包内部跑硬件扫描
/// （`iw dev <iface> scan` / `wpa_cli scan` 解析），同步返回扫描到的周边网络列表。
/// 扫描是硬件只读操作（不依赖网络/LLM），与首配「零网络零 LLM」铁律不冲突。
/// None = 不接线（仅 UI 演示·扫描列表恒空·用户手动输入 SSID）。
pub type WifiScanHook = Box<dyn FnMut() -> Vec<super::firstboot::WifiNetwork>>;

/// shell 启动模式（cli `agentx gui --mode ...` → 对应入口）。
///
/// Firstboot/Conversation 携带 cli 注入的回复桥；Installer 携带磁盘展示列表 + 装盘/重启桥闭包。
pub enum ShellStartMode {
    /// 首次配置三步表单（开机首启）。完成后落系统 + 2s 切入 Conversation（保留既有双模语义）。
    Firstboot {
        /// firstboot done → 真落系统（网络/LLM/身份）。None = 不接线（仅 UI 演示）。
        on_firstboot_done: Option<FirstbootDoneHook>,
        /// 选中 Wi-Fi 模式 → 扫描周边网络。None = 不接线（扫描列表恒空·手动输入 SSID）。
        on_wifi_scan: Option<WifiScanHook>,
        /// 切入对话后的真回复桥。None = 退回占位串（向后兼容）。
        on_reply: Option<ReplyHook>,
        /// 系统健康一屏采集桥。None = dashboard 展示「未知」占位（向后兼容）。
        on_dashboard: Option<DashboardHook>,
        /// 本机硬件锚（64 字符 hex·由 CLI 层 compute_machine_anchor() 注入）。
        /// 空串 = 未获取（UI 在 Step 3 显示占位「计算中…」）。
        machine_anchor: String,
    },
    /// agent 对话主入口。
    Conversation {
        /// 对话真回复桥。None = 退回占位串（向后兼容）。
        on_reply: Option<ReplyHook>,
        /// 系统健康一屏采集桥。None = dashboard 展示「未知」占位（向后兼容）。
        on_dashboard: Option<DashboardHook>,
        /// 🔴 设置(reconfig)完成 → 真落系统（网络/LLM/身份）。**必须接**——
        /// 装完后进程从 Conversation 模式启动，用户点【设置】重配 LLM 完成时靠这个 hook 写
        /// llm.json；缺它则"配了也不生效"（reconfig 完成无人落盘）。None = 不接线（仅 UI 演示）。
        on_firstboot_done: Option<FirstbootDoneHook>,
        /// 设置里网络步选 Wi-Fi → 扫描。None = 不接线（手动输 SSID）。
        on_wifi_scan: Option<WifiScanHook>,
    },
    /// 装机引导五步（live ISO 启动后）。
    Installer {
        /// 候选磁盘展示模型（cli 已按 index 对齐物理 BlockDevice）。
        disks: Vec<DiskInfo>,
        /// 选盘 index → 装盘进度 Receiver（spawn 后台 DiskInstaller 线程）。
        on_install: InstallLauncher,
        /// 安装完成后触发重启。
        on_reboot: RebootHook,
    },
}

// ─── Linux keycode 常量（来自 linux/input-event-codes.h）────────────────────

const KEY_ESC: u32 = 1;
const KEY_1: u32 = 2;
const KEY_2: u32 = 3;
const KEY_3: u32 = 4;
const KEY_4: u32 = 5;
const KEY_5: u32 = 6;
const KEY_6: u32 = 7;
const KEY_7: u32 = 8;
const KEY_8: u32 = 9;
const KEY_9: u32 = 10;
const KEY_0: u32 = 11;
const KEY_MINUS: u32 = 12;
const KEY_EQUAL: u32 = 13;
const KEY_BACKSPACE: u32 = 14;
const KEY_TAB: u32 = 15;
const KEY_Q: u32 = 16;
const KEY_W: u32 = 17;
const KEY_E: u32 = 18;
const KEY_R: u32 = 19;
const KEY_T: u32 = 20;
const KEY_Y: u32 = 21;
const KEY_U: u32 = 22;
const KEY_I: u32 = 23;
const KEY_O: u32 = 24;
const KEY_P: u32 = 25;
const KEY_LEFTBRACE: u32 = 26;
const KEY_RIGHTBRACE: u32 = 27;
const KEY_ENTER: u32 = 28;
const KEY_A: u32 = 30;
const KEY_S: u32 = 31;
const KEY_D: u32 = 32;
const KEY_F: u32 = 33;
const KEY_G: u32 = 34;
const KEY_H: u32 = 35;
const KEY_J: u32 = 36;
const KEY_K: u32 = 37;
const KEY_L: u32 = 38;
const KEY_SEMICOLON: u32 = 39;
const KEY_APOSTROPHE: u32 = 40;
const KEY_GRAVE: u32 = 41;
const KEY_BACKSLASH: u32 = 43;
const KEY_Z: u32 = 44;
const KEY_X: u32 = 45;
const KEY_C: u32 = 46;
const KEY_V: u32 = 47;
const KEY_B: u32 = 48;
const KEY_N: u32 = 49;
const KEY_M: u32 = 50;
const KEY_COMMA: u32 = 51;
const KEY_DOT: u32 = 52;
const KEY_SLASH: u32 = 53;
const KEY_SPACE: u32 = 57;
/// 左右 Shift（修饰键·用于 Shift+Tab 反向切焦点·来自 input-event-codes.h）
const KEY_LEFTSHIFT: u32 = 42;
const KEY_RIGHTSHIFT: u32 = 54;
/// 左右 Ctrl（修饰键·Ctrl+Space = 中英输入法切换·来自 input-event-codes.h）
const KEY_LEFTCTRL: u32 = 29;
const KEY_RIGHTCTRL: u32 = 97;
/// 方向键（badge/选项组内移动 / 焦点切换·来自 input-event-codes.h）
const KEY_UP: u32 = 103;
const KEY_LEFT: u32 = 105;
const KEY_RIGHT: u32 = 106;
const KEY_DOWN: u32 = 108;
/// 行首 / 行尾键（input-event-codes.h·文本编辑光标移动）
const KEY_HOME: u32 = 102;
const KEY_END: u32 = 107;

/// BTN_LEFT（鼠标左键）= 272
const BTN_LEFT: u32 = 272;
/// BTN_RIGHT（鼠标右键）= 273（弹上下文菜单）
const BTN_RIGHT: u32 = 273;

/// 将 Linux keycode 映射到 ASCII 字符（US 布局·按 shift 修饰键产生大写/上档符号）
///
/// `shift` = 当前 Shift 是否按下（由 shell 跟踪 data.shift_down）。URL/密钥输入必须支持
/// 上档符号（尤其 `:` = Shift+`;`·`_` = Shift+`-`·`?` = Shift+`/`），否则填不出 `https://...`。
/// 返回 None = 非字符键（由调用方处理 Tab/Enter/Esc/Backspace 等控制键）
fn keycode_to_char(key: u32, shift: bool) -> Option<char> {
    let c = match key {
        KEY_1 => if shift { '!' } else { '1' },
        KEY_2 => if shift { '@' } else { '2' },
        KEY_3 => if shift { '#' } else { '3' },
        KEY_4 => if shift { '$' } else { '4' },
        KEY_5 => if shift { '%' } else { '5' },
        KEY_6 => if shift { '^' } else { '6' },
        KEY_7 => if shift { '&' } else { '7' },
        KEY_8 => if shift { '*' } else { '8' },
        KEY_9 => if shift { '(' } else { '9' },
        KEY_0 => if shift { ')' } else { '0' },
        KEY_MINUS => if shift { '_' } else { '-' },
        KEY_EQUAL => if shift { '+' } else { '=' },
        KEY_Q => if shift { 'Q' } else { 'q' },
        KEY_W => if shift { 'W' } else { 'w' },
        KEY_E => if shift { 'E' } else { 'e' },
        KEY_R => if shift { 'R' } else { 'r' },
        KEY_T => if shift { 'T' } else { 't' },
        KEY_Y => if shift { 'Y' } else { 'y' },
        KEY_U => if shift { 'U' } else { 'u' },
        KEY_I => if shift { 'I' } else { 'i' },
        KEY_O => if shift { 'O' } else { 'o' },
        KEY_P => if shift { 'P' } else { 'p' },
        KEY_LEFTBRACE => if shift { '{' } else { '[' },
        KEY_RIGHTBRACE => if shift { '}' } else { ']' },
        KEY_A => if shift { 'A' } else { 'a' },
        KEY_S => if shift { 'S' } else { 's' },
        KEY_D => if shift { 'D' } else { 'd' },
        KEY_F => if shift { 'F' } else { 'f' },
        KEY_G => if shift { 'G' } else { 'g' },
        KEY_H => if shift { 'H' } else { 'h' },
        KEY_J => if shift { 'J' } else { 'j' },
        KEY_K => if shift { 'K' } else { 'k' },
        KEY_L => if shift { 'L' } else { 'l' },
        KEY_SEMICOLON => if shift { ':' } else { ';' },
        KEY_APOSTROPHE => if shift { '"' } else { '\'' },
        KEY_GRAVE => if shift { '~' } else { '`' },
        KEY_BACKSLASH => if shift { '|' } else { '\\' },
        KEY_Z => if shift { 'Z' } else { 'z' },
        KEY_X => if shift { 'X' } else { 'x' },
        KEY_C => if shift { 'C' } else { 'c' },
        KEY_V => if shift { 'V' } else { 'v' },
        KEY_B => if shift { 'B' } else { 'b' },
        KEY_N => if shift { 'N' } else { 'n' },
        KEY_M => if shift { 'M' } else { 'm' },
        KEY_COMMA => if shift { '<' } else { ',' },
        KEY_DOT => if shift { '>' } else { '.' },
        KEY_SLASH => if shift { '?' } else { '/' },
        KEY_SPACE => ' ',
        _ => return None,
    };
    Some(c)
}

/// 把 Linux keycode 映射成 librime 要的 X11 keysym（喂给 RimeProcessKey）。
/// 返回 None = 不喂给输入法（如 Tab·留给焦点导航）。可见字符 keysym == 其 ASCII 码。
fn conv_key_to_keysym(key: u32, shift: bool) -> Option<i32> {
    match key {
        KEY_BACKSPACE => Some(super::rime::XK_BACKSPACE),
        KEY_ENTER => Some(super::rime::XK_RETURN),
        KEY_ESC => Some(super::rime::XK_ESCAPE),
        KEY_LEFT => Some(super::rime::XK_LEFT),
        KEY_RIGHT => Some(super::rime::XK_RIGHT),
        KEY_UP => Some(super::rime::XK_UP),
        KEY_DOWN => Some(super::rime::XK_DOWN),
        KEY_TAB => None, // Tab 留给焦点导航·不喂输入法
        k => keycode_to_char(k, shift).map(|c| c as i32),
    }
}

/// 根据命中元素生成对应的 FirstbootEvent（None = 由 shell 层直接处理）
fn hit_to_event(hit: &HitElement) -> Option<FirstbootEvent> {
    match hit {
        HitElement::NextButton => Some(FirstbootEvent::NextStep),
        HitElement::PrevButton => Some(FirstbootEvent::PrevStep),
        HitElement::FinishButton => Some(FirstbootEvent::NextStep), // 完成 = NextStep
        HitElement::SkipButton => Some(FirstbootEvent::Skip),
        HitElement::NetworkModeBadge(i) => {
            Some(FirstbootEvent::OptionSelect {
                field_id: FieldId::NetworkMode,
                option_index: *i,
            })
        }
        HitElement::LlmModeBadge(i) => {
            Some(FirstbootEvent::OptionSelect {
                field_id: FieldId::LlmMode,
                option_index: *i,
            })
        }
        HitElement::LlmProviderBadge(i) => {
            // 厂商预设选择（选厂商→自动填 base_url/默认模型·见 firstboot.rs apply）
            Some(FirstbootEvent::OptionSelect {
                field_id: FieldId::LlmProvider,
                option_index: *i,
            })
        }
        HitElement::IdentityModeBadge(i) => {
            Some(FirstbootEvent::OptionSelect {
                field_id: FieldId::IdentityMode,
                option_index: *i,
            })
        }
        HitElement::TimezoneModeBadge(i) => {
            Some(FirstbootEvent::OptionSelect {
                field_id: FieldId::TimezoneMode,
                option_index: *i,
            })
        }
        HitElement::WifiScanRow(i) => {
            // 点击扫描列表行 = 选中该 SSID（填入 ssid·加密网络焦点跳密码框）
            Some(FirstbootEvent::SelectScannedSsid { index: *i })
        }
        HitElement::InputField(_) => {
            // 点击字段 = 聚焦，由 shell 层直接设 focused_field，不走 apply
            None
        }
    }
}

// ─── 顶层模式（首配向导 → 对话主入口）────────────────────────────────────────

/// shell 顶层模式：首配完成 2s 后由 Firstboot 单向切入 Conversation（v1 不回退）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppMode {
    /// 首配三步表单（开机首次进入·输入路由到 FirstbootState）
    Firstboot,
    /// agent 对话主入口（输入路由到 ConversationState·Esc = 退出 shell）
    Conversation,
    /// 装机引导五步（live ISO 启动·输入路由到 InstallerState·Complete 触发重启后退出）
    Installer,
    /// 系统健康一屏（从 Conversation 顶栏入口切入·点【返回对话】/ Esc 切回 Conversation）
    Dashboard,
}

/// 安装器命中元素 → InstallerEvent（None = 由 shell 层直接处理 / 无对应事件）。
///
/// 磁盘卡 / 语言行点击带 index；按钮转 NextStep / PrevStep。ProgressTick 不经点击产生
/// （由装盘后台线程经 channel 驱动）。
fn installer_hit_to_event(hit: &InstallerHitElement) -> Option<InstallerEvent> {
    match hit {
        InstallerHitElement::NextButton => Some(InstallerEvent::NextStep),
        InstallerHitElement::PrevButton => Some(InstallerEvent::PrevStep),
        InstallerHitElement::LanguageRow(i) => Some(InstallerEvent::SelectLanguage(*i)),
        InstallerHitElement::DiskCard(i) => Some(InstallerEvent::SelectDisk(*i)),
    }
}

// ─── AgentXGuiShell ──────────────────────────────────────────────────────────

/// AgentX 桌面 shell 完整实现（批次3·首配完整交互·WP-1B 多语言文字）
///
/// 字段 drop 顺序（声明序）：drm → renderer → _input → _session
/// _input 先于 _session drop，保证 SeatInterface 裸指针在 close_restricted 时有效。
/// text_renderer 持有 FontSystem（DejaVu+NotoSansSC）·每帧复用·不重建。
pub struct AgentXGuiShell {
    drm: DrmBackend,
    renderer: VelloRenderer,
    shell_state: ShellState,
    firstboot_state: FirstbootState,
    text_renderer: TextRenderer,
    /// 启动模式（决定 run_loop 初始 AppMode 与 installer 桥的挂载）。
    start_mode: ShellStartMode,
    _input: InputBackend,
    _session: Box<GuiSession>,
}

impl AgentXGuiShell {
    /// 组装 shell（默认 Firstboot 模式·向后兼容既有 `new()?.run_loop()` 调用）。
    pub fn new() -> GuiResult<Self> {
        Self::new_with_mode(ShellStartMode::Firstboot {
            on_firstboot_done: None,
            on_wifi_scan: None,
            on_reply: None,
            on_dashboard: None,
            machine_anchor: String::new(),
        })
    }

    /// 组装 shell 并指定启动模式（DRM 初始化 → VelloRenderer → InputBackend）。
    ///
    /// 成功后调 `run_loop()` 启动交互循环。模式决定初始 AppMode：
    /// Firstboot/Conversation 走既有路径；Installer 挂载装盘/重启桥闭包。
    pub fn new_with_mode(start_mode: ShellStartMode) -> GuiResult<Self> {
        eprintln!("[shell] 初始化 GuiSession...");
        let mut session = Box::new(GuiSession::open()?);
        eprintln!("[shell] 初始化 DrmBackend...");
        let mut drm = DrmBackend::open(&mut *session)?;
        let (w, h) = drm.dimensions();
        eprintln!("[shell] 分辨率 {}×{}", w, h);
        eprintln!("[shell] 初始化 VelloRenderer...");
        let renderer = VelloRenderer::new(w, h)?;
        eprintln!("[shell] 初始化 InputBackend...");
        // 传屏幕宽高：libinput 绝对坐标(tablet/VNC)按此换算成屏幕像素。
        let input = InputBackend::new(&mut *session, w, h)?;
        let shell_state = ShellState {
            cursor_x: (w / 2) as f64,
            cursor_y: (h / 2) as f64,
            firstboot_done: false,
        };
        eprintln!("[shell] 初始化 TextRenderer（DejaVu+NotoSansSC·多语言）...");
        let text_renderer = TextRenderer::new();
        eprintln!("[shell] 所有部件就绪");

        Ok(Self {
            drm,
            renderer,
            shell_state,
            firstboot_state: FirstbootState::default(),
            text_renderer,
            start_mode,
            _input: input,
            _session: session,
        })
    }

    /// 启动首配交互循环（by-value，消耗 self）。
    ///
    /// 阻塞运行直到首配完成（step==Done 后 2 秒）。
    /// Example 用法：`AgentXGuiShell::new()?.run_loop()?`
    pub fn run_loop(self) -> GuiResult<()> {
        // 解构 self，将字段 move 进局部变量
        let AgentXGuiShell {
            mut drm,
            mut renderer,
            shell_state,
            mut firstboot_state,
            text_renderer,
            start_mode,
            _input: input,
            _session: session,
        } = self;

        let (w, h) = drm.dimensions();

        // ── 按启动模式拆出初始 AppMode + installer 状态/桥闭包 ──────────────────
        // Installer 模式：用 cli 传入的磁盘列表构造 InstallerState（Welcome 起步），
        // 并把装盘/重启桥闭包挪进局部变量供 AppData 持有。
        #[allow(clippy::type_complexity)]
        let (
            initial_mode,
            installer_state,
            install_launcher,
            reboot_hook,
            mut reply_hook,
            mut firstboot_done_hook,
            mut dashboard_hook,
            mut wifi_scan_hook,
        ): (
            AppMode,
            Option<InstallerState>,
            Option<InstallLauncher>,
            Option<RebootHook>,
            Option<ReplyHook>,
            Option<FirstbootDoneHook>,
            Option<DashboardHook>,
            Option<WifiScanHook>,
        ) = match start_mode {
            ShellStartMode::Firstboot {
                on_firstboot_done,
                on_wifi_scan,
                on_reply,
                on_dashboard,
                machine_anchor: anchor_init,
            } => {
                // 把锚注入 firstboot_state（Shell 的公共可变字段·在 AppData 构造前赋值）
                firstboot_state.machine_anchor = anchor_init;
                (
                    AppMode::Firstboot,
                    None,
                    None,
                    None,
                    on_reply,
                    on_firstboot_done,
                    on_dashboard,
                    on_wifi_scan,
                )
            }
            ShellStartMode::Conversation {
                on_reply,
                on_dashboard,
                on_firstboot_done,
                on_wifi_scan,
            } => {
                // 🔴 on_firstboot_done 必须从此变体透传——否则对话模式启动的进程做不了设置重配落盘。
                (
                    AppMode::Conversation,
                    None,
                    None,
                    None,
                    on_reply,
                    on_firstboot_done,
                    on_dashboard,
                    on_wifi_scan,
                )
            }
            ShellStartMode::Installer {
                disks,
                on_install,
                on_reboot,
            } => (
                AppMode::Installer,
                Some(InstallerState::new(disks)),
                Some(on_install),
                Some(on_reboot),
                None,
                None,
                None,
                None,
            ),
        };

        // ── 首帧渲染 + set_crtc（建立 DRM modeset·按初始模式选页避免闪首配）─────
        {
            let mut tmp_text = TextRenderer::new(); // 首帧用临时 renderer（避免 move）
            let first_frame = build_frame_for_mode(
                &mut renderer, initial_mode, &firstboot_state,
                installer_state.as_ref(), &ConversationState::welcome(),
                w, h, shell_state.cursor_x, shell_state.cursor_y,
                &mut tmp_text,
            )?;
            drm.present(&first_frame)?;
        }
        eprintln!("[shell] 首帧上屏，建立 DRM modeset 成功（mode={initial_mode:?}）");

        // ── calloop AppData ──────────────────────────────────────────────────

        /// calloop 共享数据
        /// drop 顺序（声明序）：drm→renderer→input→session
        struct AppData {
            drm: DrmBackend,
            renderer: VelloRenderer,
            text: TextRenderer, // WP-1B：持有 FontSystem（DejaVu+NotoSansSC）·每帧复用
            input: InputBackend,
            session: Box<GuiSession>,
            shell: ShellState,
            firstboot: FirstbootState,
            width: u32,
            height: u32,
            start: Instant,
            done: bool,
            error: Option<String>,
            frame_count: u64,
            done_at: Option<Instant>,
            /// 顶层模式：Firstboot → Conversation 单向切换（done_at 到 2s 触发）
            mode: AppMode,
            /// 对话状态（welcome 占位初始化·切入对话模式时不重建，保留欢迎消息）
            conversation: ConversationState,
            /// 首配模式当前悬停元素（PointerMotion 时 hit_test 更新·驱动 hover 态渲染）
            hovered_fb: Option<HitElement>,
            /// 对话模式当前悬停元素
            hovered_conv: Option<ConvHitElement>,
            // ── Installer 模式专用（非 Installer 模式恒 None）────────────────────
            /// 装机引导状态机（五步·磁盘列表由 cli 注入）。
            installer: Option<InstallerState>,
            /// 安装器模式当前悬停元素。
            hovered_installer: Option<InstallerHitElement>,
            /// 选盘 index → 装盘进度 Receiver 的桥闭包（cli 提供·内部 spawn 后台线程）。
            install_launcher: Option<InstallLauncher>,
            /// 当前装盘进度 Receiver（Confirm→Progress 触发后由 launcher 返回·每帧 drain）。
            install_rx: Option<Receiver<InstallProgress>>,
            /// Complete 步重启闭包（cli 提供·dry-run/非 root 降级）。
            reboot_hook: Option<RebootHook>,
            /// 重启已触发标记（防 Complete 步每帧重复触发 reboot）。
            reboot_fired: bool,
            // ── P0-4 对话真回复桥 ──────────────────────────────────────────────
            /// 用户文本 → 回复 Receiver 的桥闭包（cli 提供·内部 spawn 后台 LLM 线程）。
            reply_hook: Option<ReplyHook>,
            /// 当前在途回复 Receiver（submit/批准/拒绝 触发后由 hook 返回·每帧 drain）。
            reply_rx: Option<Receiver<ReplyResult>>,
            /// 在途回复发起时刻（超时降级用：超过 REPLY_TIMEOUT 仍未到 → 提示重试）。
            reply_started_at: Option<Instant>,
            // ── P0-3 firstboot 落系统桥 ────────────────────────────────────────
            /// firstboot done → 真落系统的桥闭包（cli 提供·内部转换 + apply_all）。
            firstboot_done_hook: Option<FirstbootDoneHook>,
            /// firstboot 已落系统标记（防 Done 步每帧重复触发 apply）。
            firstboot_applied: bool,
            /// 选中 Wi-Fi 模式 → 扫描周边网络的桥闭包（cli 提供·内部跑 iw/wpa_cli scan）。
            wifi_scan_hook: Option<WifiScanHook>,
            // ── T8 系统健康一屏 ────────────────────────────────────────────────
            /// 系统健康一屏数据采集桥（cli 提供·进入 dashboard 时同步调一次刷新）。
            dashboard_hook: Option<DashboardHook>,
            /// 当前 dashboard 数据快照（进入时由 dashboard_hook 刷新·无桥时为 unknown 占位）。
            dashboard: DashboardState,
            /// dashboard 模式当前悬停元素。
            hovered_dashboard: Option<DashboardHitElement>,
            /// T6：Shift 键当前是否按下（用于 Shift+Tab 反向切焦点·libinput key 事件不带修饰位）。
            shift_down: bool,
            /// Ctrl 键当前是否按下（用于 Ctrl+Space 中英输入法切换）。
            ctrl_down: bool,
            /// 中文输入法引擎：嵌入 librime（成熟引擎·分词/联想/全套快捷键·dlopen 优雅降级）。
            /// None = librime 不可用 → 英文直通。对话主入口的中文输入走它。
            rime: Option<super::rime::RimeEngine>,
            /// 对话输入域的成熟文本编辑模型（cosmic-text·光标/选区/复制粘贴/点击命中）。
            /// 是编辑真源；每次编辑后同步 `conversation.input_buffer = conv_input.text()`，
            /// 让既有渲染/提交/librime 上屏路径零改动继续工作。
            conv_input: super::text_edit::TextField,
            /// 进程内剪贴板（AgentOS X 单应用对话 OS·无跨应用复制需求·Ctrl+C/X/V 用它）。
            /// 系统级剪贴板服务（全系统一份·typed 内容·对话/字段/消息气泡共用）。
            clipboard: super::clipboard::Clipboard,
            /// 对话输入框内左键是否按住（拖选用·按下在框内置 true·松开 false）。
            conv_dragging: bool,
            /// 上次在对话输入框左键按下的时刻（双击选词检测·间隔 < 400ms 判双击）。
            last_input_click: Option<Instant>,
            /// 首配当前焦点字段的成熟文本编辑器（与对话同款 cosmic-text·光标/选区/复制粘贴）。
            /// 焦点切到某字段时把该字段值灌进来；编辑后同步回 FirstbootState。
            fb_input: super::text_edit::TextField,
            /// fb_input 当前装的是哪个字段（用于检测焦点切换→重新灌值）。
            fb_loaded_field: Option<super::firstboot::FieldId>,
            /// 首配字段内左键是否按住（拖选）。
            fb_dragging: bool,
            /// 右键上下文菜单（复制/剪切/粘贴/全选）·None=未弹出。
            context_menu: Option<super::context_menu::ContextMenu>,
            /// 上下文菜单当前 hover 项下标（驱动高亮）。
            hovered_menu: Option<usize>,
            /// 右键命中消息气泡/只读文本时暂存其文本（菜单「复制」复制它·非编辑器选区）。
            menu_bubble_text: Option<String>,
        }

        /// 对话回复超时（后台 LLM 线程断连/超时 → 降级提示，不卡死 thinking）。
        /// 90s：agentic 工具调用（LLM 多轮 + 浏览器启动 + 联网搜索抽取）比纯聊天慢，
        /// 45s 对工具型回复偏紧（DeepSeek 单轮可 10-20s·两轮 + 浏览器搜索易超）。
        const REPLY_TIMEOUT: Duration = Duration::from_secs(90);

        // ── Installer 模式 AppData 辅助（嵌套 fn·命名 run_loop 内局部 AppData 类型）──

        /// 每帧 drain 装盘进度 channel → ProgressTick 推状态机。
        /// 线程结束（done）后断开 Receiver（disconnect 后 try_recv 返回 Err 自然停）。
        fn drain_install_progress(data: &mut AppData) {
            let Some(rx) = data.install_rx.as_ref() else { return };
            // 一次 drain 全部待处理消息（避免渲染节流下进度堆积滞后）。
            let mut ticks: Vec<InstallProgress> = Vec::new();
            while let Ok(p) = rx.try_recv() {
                ticks.push(p);
            }
            let mut disconnect = false;
            for p in ticks {
                if let Some(st) = data.installer.as_mut() {
                    st.apply(InstallerEvent::ProgressTick {
                        percent: p.percent,
                        stage: p.stage.clone(),
                    });
                }
                if p.failed {
                    // 写盘失败：把错误显示在进度阶段文案（状态机停在 Progress·不转 Complete）。
                    eprintln!("[shell:installer] 装盘失败: {}", p.stage);
                    if let Some(st) = data.installer.as_mut() {
                        st.validation_error = Some(p.stage.clone());
                    }
                }
                if p.done {
                    disconnect = true;
                }
            }
            if disconnect {
                // 线程结束·释放 Receiver（后续帧不再 drain）。
                data.install_rx = None;
            }
        }

        /// 切入 Wi-Fi 模式时跑一次扫描：先置「扫描中」标志，调 hook 取周边网络喂回状态机。
        /// 无 hook（仅 UI 演示）则只置标志后立即清空（列表恒空·用户手动输入 SSID）。
        fn trigger_wifi_scan(data: &mut AppData) {
            data.firstboot.apply(super::firstboot::FirstbootEvent::WifiScanStarted);
            let networks = match data.wifi_scan_hook.as_mut() {
                Some(hook) => hook(),
                None => Vec::new(),
            };
            data.firstboot
                .apply(super::firstboot::FirstbootEvent::WifiScanResult { networks });
            eprintln!(
                "[shell:firstboot] Wi-Fi 扫描完成，{} 个网络",
                data.firstboot.wifi_scan.len()
            );
        }

        /// 指针移动后按当前模式刷新 hover 元素（相对/绝对指针事件共用）。
        fn refresh_hover(data: &mut AppData) {
            let cx = data.shell.cursor_x;
            let cy = data.shell.cursor_y;
            // 上下文菜单打开时优先更新菜单 hover（高亮）。
            if let Some(menu) = data.context_menu.as_ref() {
                data.hovered_menu = menu.hit_index(cx, cy);
            }
            match data.mode {
                AppMode::Firstboot => {
                    let layout = firstboot_layout(&data.firstboot, data.width, data.height);
                    data.hovered_fb = layout.hit_test(cx, cy);
                }
                AppMode::Conversation => {
                    data.hovered_conv = if data.conversation.pending_approval.is_some() {
                        approval_layout(data.width, data.height).hit_test(cx, cy)
                    } else {
                        conversation_layout(data.width, data.height).hit_test(cx, cy)
                    };
                }
                AppMode::Installer => {
                    if let Some(st) = data.installer.as_ref() {
                        let layout = installer_layout(st, data.width, data.height);
                        data.hovered_installer = layout.hit_test(cx, cy);
                    }
                }
                AppMode::Dashboard => {
                    let layout = dashboard_layout(data.width, data.height);
                    data.hovered_dashboard = layout.hit_test(cx, cy);
                }
            }
        }

        /// 点击对话顶栏【设置】= 重开首配向导（重配网络/模型/身份）。
        /// 重开首配向导（设置）。**不重置已有配置**——保留当前网络/LLM/身份值，
        /// 让用户在原配置基础上改（开设置不该把之前配的清成默认·否则完成时会把配置覆盖丢失）。
        /// 仅把步骤拨回第一步 + 清焦点/校验/完成标志，允许再走一遍向导落系统。
        fn enter_reconfig(data: &mut AppData) {
            eprintln!("[shell] 进入重配（设置）→ 重开首配向导（保留当前配置）");
            data.firstboot.current_step = super::firstboot::FirstbootStep::NetworkSetup;
            data.firstboot.focus = None;
            data.firstboot.focused_field = None;
            data.firstboot.validation_errors.clear();
            data.fb_loaded_field = None;
            data.firstboot_applied = false; // 允许再次落系统
            data.done_at = None;
            data.shell.firstboot_done = false;
            if let Some(r) = data.rime.as_ref() {
                r.clear();
            }
            data.mode = AppMode::Firstboot;
        }

        /// IME 上屏：把中文串逐字符送入对话输入缓冲。
        /// 把对话输入域编辑模型 conv_input 的文本同步回 conversation.input_buffer，
        /// 让既有渲染（读 input_buffer）/提交/发送按钮判空 零改动继续工作。
        fn conv_sync(data: &mut AppData) {
            data.conversation.input_buffer = data.conv_input.text();
        }

        /// 对话输入框拖选：把当前指针 x 映射到文字内偏移·扩展选区。
        /// 仅在 conv_dragging（左键在输入框内按下未松）时由 motion 调用。
        fn conv_drag_to(data: &mut AppData) {
            let ib = conversation_layout(data.width, data.height).input_box;
            let x = (data.shell.cursor_x - (ib.x0 + 14.0)).max(0.0) as i32;
            {
                let fs = data.text.font_system_mut();
                data.conv_input.drag(fs, x, 4);
            }
            conv_sync(data);
        }

        /// 首配字段拖选：指针 x 映射到字段文字内偏移·扩展选区（仅 fb_dragging 时由 motion 调）。
        fn fb_drag_to(data: &mut AppData) {
            let fid = match &data.firstboot.focused_field {
                Some(f) => f.clone(),
                None => return,
            };
            let layout = firstboot_layout(&data.firstboot, data.width, data.height);
            let field_x0 = layout
                .input_fields
                .iter()
                .find(|(id, _, _)| *id == fid)
                .map(|(_, r, _)| r.x0)
                .unwrap_or(0.0);
            let x = (data.shell.cursor_x - (field_x0 + 12.0)).max(0.0) as i32;
            let fs = data.text.font_system_mut();
            data.fb_input.drag(fs, x, 4);
        }

        /// 右键弹上下文菜单（按当前活动编辑器的选区/文本/剪贴板状态决定项可用性）。
        /// 无活动编辑器（installer/dashboard 等）→ 不弹。
        fn open_context_menu(data: &mut AppData) {
            data.menu_bubble_text = None;
            let (cx, cy) = (data.shell.cursor_x, data.shell.cursor_y);
            // 先建一个未定位的菜单（拿到尺寸做钳位），bubble=只读复制 / editor=四项。
            let menu = match data.mode {
                AppMode::Conversation => {
                    let over_input =
                        conversation_layout(data.width, data.height).input_box.contains(cx, cy);
                    if over_input {
                        super::context_menu::ContextMenu::standard(
                            0.0,
                            0.0,
                            data.conv_input.has_selection(),
                            data.clipboard.has_clipboard(),
                            !data.conv_input.text().is_empty(),
                        )
                    } else if let Some(t) = super::conversation_ui::message_bubble_at(
                        &data.conversation,
                        data.width,
                        data.height,
                        &mut data.text,
                        cx,
                        cy,
                    ) {
                        // 消息气泡/只读文本：仅「复制」（复制整条）。
                        data.menu_bubble_text = Some(t);
                        super::context_menu::ContextMenu::bubble_copy(0.0, 0.0)
                    } else {
                        return; // 空白处右键不弹
                    }
                }
                AppMode::Firstboot if data.firstboot.focused_field.is_some() => {
                    fb_focus_sync(data);
                    super::context_menu::ContextMenu::standard(
                        0.0,
                        0.0,
                        data.fb_input.has_selection(),
                        data.clipboard.has_clipboard(),
                        !data.fb_input.text().is_empty(),
                    )
                }
                _ => return,
            };
            // 钳位防溢出屏幕。
            let menu_w = super::context_menu::ContextMenu::W;
            let menu_h = menu.height();
            let mut x = cx;
            let mut y = cy;
            if x + menu_w > data.width as f64 {
                x = data.width as f64 - menu_w - 4.0;
            }
            if y + menu_h > data.height as f64 {
                y = data.height as f64 - menu_h - 4.0;
            }
            let mut menu = menu;
            menu.x = x.max(0.0);
            menu.y = y.max(0.0);
            data.context_menu = Some(menu);
            data.hovered_menu = None;
        }

        /// 执行菜单动作到当前活动编辑器（复制/剪切→系统剪贴板·粘贴←剪贴板·全选）。
        fn perform_menu_action(data: &mut AppData, action: super::context_menu::MenuAction) {
            use super::context_menu::MenuAction as MA;
            // 消息气泡/只读文本「复制」：复制暂存的整条文本（非编辑器选区）。
            if let Some(t) = data.menu_bubble_text.take() {
                if matches!(action, MA::Copy) {
                    data.clipboard.copy_text(t);
                }
                return;
            }
            match data.mode {
                AppMode::Conversation => match action {
                    MA::Copy => {
                        if let Some(s) = data.conv_input.copy() {
                            data.clipboard.copy_text(s);
                        }
                    }
                    MA::Cut => {
                        let cut = {
                            let fs = data.text.font_system_mut();
                            data.conv_input.cut(fs)
                        };
                        if let Some(s) = cut {
                            data.clipboard.copy_text(s);
                        }
                        conv_sync(data);
                    }
                    MA::Paste => {
                        if let Some(cb) = data.clipboard.paste_text().map(|s| s.to_string()) {
                            conv_insert_str(data, &cb);
                        }
                    }
                    MA::SelectAll => {
                        let fs = data.text.font_system_mut();
                        data.conv_input.select_all(fs);
                        conv_sync(data);
                    }
                },
                AppMode::Firstboot if data.firstboot.focused_field.is_some() => {
                    fb_focus_sync(data);
                    match action {
                        MA::Copy => {
                            if let Some(s) = data.fb_input.copy() {
                                data.clipboard.copy_text(s);
                            }
                        }
                        MA::Cut => {
                            let cut = {
                                let fs = data.text.font_system_mut();
                                data.fb_input.cut(fs)
                            };
                            if let Some(s) = cut {
                                data.clipboard.copy_text(s);
                            }
                            fb_commit(data);
                        }
                        MA::Paste => {
                            if let Some(cb) = data.clipboard.paste_text().map(|s| s.to_string()) {
                                fb_insert_str(data, &cb);
                            }
                        }
                        MA::SelectAll => {
                            let fs = data.text.font_system_mut();
                            data.fb_input.select_all(fs);
                        }
                    }
                }
                _ => {}
            }
        }

        fn conv_insert_str(data: &mut AppData, s: &str) {
            // 在光标处插入（librime 上屏 / 粘贴 / 英文直通都走这）·选区存在则替换。
            let fs = data.text.font_system_mut();
            data.conv_input.insert_str(fs, s);
            conv_sync(data);
        }

        /// IME 上屏：把中文串追加到 firstboot 当前焦点字段。
        fn fb_insert_str(data: &mut AppData, s: &str) {
            if s.is_empty() {
                return;
            }
            fb_focus_sync(data);
            {
                let fs = data.text.font_system_mut();
                data.fb_input.insert_str(fs, s);
            }
            fb_commit(data);
        }

        /// 焦点切到某字段时把字段当前值灌进编辑器（光标置末尾）。
        /// 焦点未变则不动（不打断编辑中状态）。
        fn fb_focus_sync(data: &mut AppData) {
            if data.firstboot.focused_field == data.fb_loaded_field {
                return;
            }
            let fid = data.firstboot.focused_field.clone();
            if let Some(ref f) = fid {
                let val = get_field_value(&data.firstboot, f);
                let fs = data.text.font_system_mut();
                data.fb_input.set_text(fs, &val);
                data.fb_input.end(fs, false);
            }
            data.fb_loaded_field = fid;
        }

        /// 把编辑器文本写回 FirstbootState（保留既有校验/apply 路径）。
        fn fb_commit(data: &mut AppData) {
            if let Some(fid) = data.firstboot.focused_field.clone() {
                let val = data.fb_input.text();
                let done = data.firstboot.apply(FirstbootEvent::TextInput {
                    field_id: fid,
                    value: val,
                });
                if done {
                    data.shell.firstboot_done = true;
                }
            }
        }

        /// 安装器左键命中 → InstallerEvent；Confirm→Progress 跃迁时拉起装盘后台线程。
        fn handle_installer_click(data: &mut AppData) {
            let (cx, cy) = (data.shell.cursor_x, data.shell.cursor_y);
            let Some(st) = data.installer.as_ref() else { return };
            let layout = installer_layout(st, data.width, data.height);
            let Some(hit) = layout.hit_test(cx, cy) else { return };
            eprintln!("[shell:installer] 命中: {hit:?}");
            // T6：点击同步键盘焦点（焦点环可见·Tab 接续）。
            if let Some(st) = data.installer.as_mut() {
                use super::installer::InstallerFocus;
                st.focus = match &hit {
                    InstallerHitElement::NextButton => Some(InstallerFocus::NextButton),
                    InstallerHitElement::PrevButton => Some(InstallerFocus::PrevButton),
                    InstallerHitElement::LanguageRow(i) => Some(InstallerFocus::LanguageRow(*i)),
                    InstallerHitElement::DiskCard(i) => Some(InstallerFocus::DiskCard(*i)),
                };
            }
            // NextButton 在 Confirm 步 = 「开始安装」：apply 后若进入 Progress 则拉起装盘线程。
            if let Some(ev) = installer_hit_to_event(&hit) {
                let was_confirm = matches!(
                    data.installer.as_ref().map(|s| s.step),
                    Some(InstallerStep::Confirm)
                );
                let is_next = matches!(ev, InstallerEvent::NextStep);
                if let Some(st) = data.installer.as_mut() {
                    st.apply(ev);
                }
                if was_confirm && is_next {
                    maybe_launch_install(data);
                }
            }
        }

        /// 键盘 Enter = 安装器「继续」：等价 NextButton（含 Confirm→Progress 拉起装盘）。
        fn apply_installer_next(data: &mut AppData) {
            let was_confirm = matches!(
                data.installer.as_ref().map(|s| s.step),
                Some(InstallerStep::Confirm)
            );
            if let Some(st) = data.installer.as_mut() {
                st.apply(InstallerEvent::NextStep);
            }
            if was_confirm {
                maybe_launch_install(data);
            }
        }

        /// T6：键盘激活当前安装器焦点元素（回车/空格）。
        /// 与点击同语义：若激活按钮造成 Confirm→Progress 跃迁，则拉起装盘后台线程。
        fn activate_installer_focus(data: &mut AppData) {
            let was_confirm = matches!(
                data.installer.as_ref().map(|s| s.step),
                Some(InstallerStep::Confirm)
            );
            let ev = data.installer.as_mut().and_then(|st| st.activate_focus());
            let is_next = matches!(ev, Some(InstallerEvent::NextStep));
            if was_confirm && is_next {
                maybe_launch_install(data);
            }
        }

        /// 若状态机已进入 Progress 步且选定了合法磁盘 → 调 cli 桥闭包拉起装盘线程，存 Receiver。
        fn maybe_launch_install(data: &mut AppData) {
            let entered_progress = matches!(
                data.installer.as_ref().map(|s| s.step),
                Some(InstallerStep::Progress)
            );
            if !entered_progress || data.install_rx.is_some() {
                return; // 未进入 Progress（门拦下）或已在装 → 不重复拉起。
            }
            let selected = data.installer.as_ref().and_then(|s| s.selected_disk);
            let Some(idx) = selected else {
                eprintln!("[shell:installer] 内部错误：进入 Progress 但无选盘");
                return;
            };
            // D-1..D-9：把 GUI 收集的高级选项一并传给装盘桥（cli 映射成 InstallOptions）。
            let advanced = data
                .installer
                .as_ref()
                .map(|s| s.advanced.clone())
                .unwrap_or_default();
            if let Some(launcher) = data.install_launcher.as_mut() {
                eprintln!("[shell:installer] 开始装盘（disk index {idx}·高级选项 {advanced:?}）");
                let rx = launcher(idx, advanced);
                data.install_rx = Some(rx);
            } else {
                eprintln!("[shell:installer] 内部错误：缺装盘桥闭包（install_launcher=None）");
            }
        }

        // ── 对话提交（P0-4）：调 ReplyHook 拉起后台回复线程，置 thinking + 存 Receiver ──
        //
        // 与 submit_conversation 占位版的区别：不再立刻 push 固定串，而是经 cli 桥拉真回复。
        // reply_hook 缺省（None·向后兼容/UI 演示）时退回占位串。
        fn submit_conversation_via_hook(data: &mut AppData) {
            // 挂起批准时禁止提交新消息（apply 内部也已拦·此处早返不拉线程）。
            if data.conversation.pending_approval.is_some() {
                return;
            }
            // 🔴 多轮记忆：apply(Submit) 会把本轮 user 消息 push 进 messages，所以先抓「本轮之前」的
            // 全部对话历史（含开场白·跳过 System/空消息），随 Fresh 一起传给后台回复线程→reply_once_ex
            // 拼进 LLM messages。否则每轮只发最新一句·agent 失忆（"第二点"接不上上文）。
            let history: Vec<(bool, String)> = data
                .conversation
                .messages
                .iter()
                .filter(|m| {
                    matches!(
                        m.role,
                        super::conversation::ChatRole::Human
                            | super::conversation::ChatRole::Agent
                    ) && !m.text.trim().is_empty()
                })
                .map(|m| (matches!(m.role, super::conversation::ChatRole::Human), m.text.clone()))
                .collect();
            if let Some(text) = data.conversation.apply(ConversationEvent::Submit) {
                eprintln!("[shell] 对话提交: {text}（历史 {} 条）", history.len());
                // apply(Submit) 已置 agent_thinking=true。
                dispatch_reply_request(data, ReplyRequest::Fresh { text, history });
            }
        }

        /// T0p2：机主点【批准】→ 取出挂起动作，用 Approve 请求驱动回复桥真执行该高风险动作。
        fn approve_pending_via_hook(data: &mut AppData) {
            if let Some(view) = data.conversation.approve_pending() {
                eprintln!("[shell] 批准高风险动作: {}", view.tool);
                dispatch_reply_request(
                    data,
                    ReplyRequest::Approve {
                        tool: view.tool,
                        args_json: view.args_json,
                    },
                );
            }
        }

        /// T0p2：机主点【拒绝】→ 取出挂起动作，用 Reject 请求告知 runtime（绝不执行）。
        fn reject_pending_via_hook(data: &mut AppData) {
            if let Some(view) = data.conversation.reject_pending() {
                eprintln!("[shell] 拒绝高风险动作: {}", view.tool);
                dispatch_reply_request(data, ReplyRequest::Reject { tool: view.tool });
            }
        }

        /// T6：按当前对话焦点激活元素（键盘回车/空格）。
        /// 输入框 / 无焦点 → 提交；发送 → 提交；系统健康 → 进 dashboard；批准/拒绝 → 处置挂起动作。
        fn conversation_activate_focus(data: &mut AppData) {
            use super::conversation::ConvFocus;
            match data.conversation.focus {
                Some(ConvFocus::SendButton) | Some(ConvFocus::InputBox) | None => {
                    submit_conversation_via_hook(data);
                }
                Some(ConvFocus::DashboardButton) => enter_dashboard(data),
                Some(ConvFocus::ApproveButton) => approve_pending_via_hook(data),
                Some(ConvFocus::RejectButton) => reject_pending_via_hook(data),
            }
        }

        /// 统一拉起回复桥后台线程（新消息/批准/拒绝共用·thinking 已由 conversation 置位）。
        fn dispatch_reply_request(data: &mut AppData, req: ReplyRequest) {
            if let Some(hook) = data.reply_hook.as_mut() {
                if data.reply_rx.is_some() {
                    // 上一条回复还在途：忽略本次拉起（避免并发多线程）。
                    eprintln!("[shell] 上条回复在途·暂不并发拉起");
                    return;
                }
                let rx = hook(req);
                data.reply_rx = Some(rx);
                data.reply_started_at = Some(Instant::now());
            } else {
                // 无桥闭包（向后兼容/演示）：退回占位串。
                data.conversation.push_agent_reply(
                    "收到。（回复桥未接线——cli 注入 ReplyHook 后这里是真实回复。）".to_string(),
                );
            }
        }

        /// 每帧 drain 对话回复 channel：到达 → 按是否挂起批准分流；
        /// channel disconnect（后台线程 panic/退出未发）或超时 → 降级提示并清 thinking，不卡死。
        fn drain_reply(data: &mut AppData) {
            let Some(rx) = data.reply_rx.as_ref() else { return };
            match rx.try_recv() {
                Ok(result) => {
                    match result.pending {
                        // 挂起高风险动作 → 渲染批准卡片（agent 伴随文本入列·清 thinking）。
                        Some(view) => data.conversation.set_pending_approval(view, result.text),
                        // 正常回复 → 入列 Agent 消息（内部清 agent_thinking）。
                        None => data.conversation.push_agent_reply(result.text),
                    }
                    data.reply_rx = None;
                    data.reply_started_at = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    // 未到 → 检查超时降级。
                    if let Some(started) = data.reply_started_at {
                        if started.elapsed() >= REPLY_TIMEOUT {
                            eprintln!("[shell] 对话回复超时（>{:?}）→ 降级提示", REPLY_TIMEOUT);
                            data.conversation
                                .push_agent_reply("回复超时，请重试。".to_string());
                            data.reply_rx = None;
                            data.reply_started_at = None;
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // 后台线程已退出却没 send（panic/异常）→ 降级提示。
                    eprintln!("[shell] 对话回复 channel 断开（后台线程异常）→ 降级提示");
                    data.conversation
                        .push_agent_reply("回复失败，请重试。".to_string());
                    data.reply_rx = None;
                    data.reply_started_at = None;
                }
            }
        }

        /// firstboot done 首次到达 → 调 FirstbootDoneHook 真落系统（网络/LLM/身份）。
        /// firstboot_applied 防每帧重复触发；hook 缺省（None）时只 log。
        fn apply_firstboot_once(data: &mut AppData) {
            if data.firstboot_applied {
                return;
            }
            data.firstboot_applied = true;
            if let Some(hook) = data.firstboot_done_hook.as_mut() {
                eprintln!("[shell] firstboot 完成 → 落系统（网络/LLM/身份）...");
                hook(&data.firstboot);
            } else {
                eprintln!("[shell] firstboot 完成（无落系统桥·仅 UI 演示，配置未真落系统）");
            }
        }

        /// 进入系统健康一屏：先用 dashboard_hook 同步刷新数据，再切 AppMode::Dashboard。
        /// 无桥（None·演示/向后兼容）时保留 unknown 占位（展示「未知」），仍可切入查看布局。
        fn enter_dashboard(data: &mut AppData) {
            if let Some(hook) = data.dashboard_hook.as_mut() {
                let mut snapshot = hook();
                // 沿袭对话界面语言（dashboard 文案走 i18n）。
                snapshot.locale = data.conversation.locale;
                data.dashboard = snapshot;
            } else {
                data.dashboard.locale = data.conversation.locale;
            }
            data.hovered_dashboard = None;
            // T6：进入即把焦点落在唯一可交互元素（返回按钮）·键盘用户立即可见焦点环。
            data.dashboard.focus = Some(super::dashboard::DashboardFocus::BackButton);
            data.mode = AppMode::Dashboard;
            eprintln!("[shell] === 模式切换 === Conversation → Dashboard（系统健康一屏）");
        }

        /// 退出系统健康一屏 → 切回对话主入口。
        fn exit_dashboard(data: &mut AppData) {
            data.dashboard.focus = None;
            // 返回对话后清对话焦点（回到默认可打字态）。
            data.conversation.focus = None;
            data.mode = AppMode::Conversation;
            eprintln!("[shell] === 模式切换 === Dashboard → Conversation（返回对话）");
        }

        let mut event_loop: EventLoop<AppData> = EventLoop::try_new()
            .map_err(|e| GuiError::DrmInit(format!("EventLoop::try_new 失败: {e}")))?;
        let loop_handle = event_loop.handle();

        // ── dup 三个 fd ───────────────────────────────────────────────────────
        let card_fd_raw = drm.card_raw_fd();
        let drm_dup: OwnedFd = unsafe {
            let raw = libc::dup(card_fd_raw);
            if raw < 0 {
                return Err(GuiError::DrmInit(format!(
                    "dup(card_fd) 失败: {}", std::io::Error::last_os_error())));
            }
            OwnedFd::from_raw_fd(raw)
        };

        let input_fd_raw = input.as_raw_fd();
        let input_dup: OwnedFd = unsafe {
            let raw = libc::dup(input_fd_raw);
            if raw < 0 {
                return Err(GuiError::DrmInit(format!(
                    "dup(input_fd) 失败: {}", std::io::Error::last_os_error())));
            }
            OwnedFd::from_raw_fd(raw)
        };

        let mut session_boxed = session;
        let seat_fd_raw = session_boxed.seat_raw_fd()?;
        let seat_dup: OwnedFd = unsafe {
            let raw = libc::dup(seat_fd_raw);
            if raw < 0 {
                return Err(GuiError::DrmInit(format!(
                    "dup(seat_fd) 失败: {}", std::io::Error::last_os_error())));
            }
            OwnedFd::from_raw_fd(raw)
        };

        // ── queue 首次 flip（触发 DRM 事件循环·按初始模式选页）─────────────────
        let mut text_renderer_for_loop = text_renderer;
        {
            let frame = build_frame_for_mode(
                &mut renderer, initial_mode, &firstboot_state,
                installer_state.as_ref(), &ConversationState::welcome(),
                w, h, shell_state.cursor_x, shell_state.cursor_y,
                &mut text_renderer_for_loop,
            )?;
            drm.queue_flip(&frame)?;
        }

        // 对话输入域编辑模型（字号 14.0 与 conversation_ui 输入回显一致·单行不限宽）。
        // 在 text_renderer_for_loop 被移入 AppData 前用其 FontSystem 构建。
        let conv_input =
            super::text_edit::TextField::new(text_renderer_for_loop.font_system_mut(), 14.0, None);
        // 首配字段编辑器（与字段渲染同字号 14·单行不限宽）。
        let fb_input =
            super::text_edit::TextField::new(text_renderer_for_loop.font_system_mut(), 14.0, None);

        let mut app_data = AppData {
            drm,
            renderer,
            text: text_renderer_for_loop,
            input,
            session: session_boxed,
            shell: shell_state,
            firstboot: firstboot_state,
            width: w,
            height: h,
            start: Instant::now(),
            done: false,
            error: None,
            frame_count: 0,
            done_at: None,
            mode: initial_mode,
            conversation: ConversationState::welcome(),
            hovered_fb: None,
            hovered_conv: None,
            installer: installer_state,
            hovered_installer: None,
            install_launcher,
            install_rx: None,
            reboot_hook,
            reboot_fired: false,
            reply_hook: reply_hook.take(),
            reply_rx: None,
            reply_started_at: None,
            firstboot_done_hook: firstboot_done_hook.take(),
            firstboot_applied: false,
            wifi_scan_hook: wifi_scan_hook.take(),
            dashboard_hook: dashboard_hook.take(),
            dashboard: DashboardState::unknown(),
            hovered_dashboard: None,
            shift_down: false,
            ctrl_down: false,
            // 嵌入 librime（成熟中文输入法引擎·dlopen·首次会部署 schema 略慢·之后缓存）。
            // None = 不可用 → 英文直通（不崩）。
            rime: super::rime::RimeEngine::new(),
            conv_input,
            fb_input,
            fb_loaded_field: None,
            fb_dragging: false,
            context_menu: None,
            hovered_menu: None,
            menu_bubble_text: None,
            clipboard: super::clipboard::Clipboard::new(),
            conv_dragging: false,
            last_input_click: None,
        };

        // ── 注册 DRM 事件源（page-flip 完成 → 渲染下一帧）───────────────────
        loop_handle
            .insert_source(
                Generic::new(drm_dup, Interest::READ, Mode::Level),
                |_, _, data: &mut AppData| {
                    if let Err(e) = data.drm.handle_flip_events() {
                        data.error = Some(format!("handle_flip_events 失败: {e}"));
                        data.done = true;
                        return Ok(PostAction::Remove);
                    }

                    data.frame_count += 1;
                    if data.frame_count % 120 == 0 {
                        eprintln!(
                            "[shell] 帧 {} | {:.1}s | mode={:?} | step={:?} | cursor=({:.0},{:.0})",
                            data.frame_count,
                            data.start.elapsed().as_secs_f32(),
                            data.mode,
                            data.firstboot.current_step,
                            data.shell.cursor_x,
                            data.shell.cursor_y,
                        );
                    }

                    // 首配完成时记录完成时间（仅 Firstboot 模式·用于 2s 切换倒计时；
                    // 切入对话后 done_at 已置回 None，加模式守卫防止重复触发）
                    if data.mode == AppMode::Firstboot
                        && data.firstboot.current_step == FirstbootStep::Done
                        && data.done_at.is_none()
                    {
                        data.done_at = Some(Instant::now());
                        eprintln!("[shell] 首配完成！2 秒后进入对话主入口...");
                        // P0-3：切入对话前先把首配真落系统（网络/LLM/身份）。
                        // apply_firstboot_once 内部防重复；落系统结果只 log，不阻塞 2s 切换。
                        apply_firstboot_once(data);
                    }

                    // P0-4：对话回复 channel 每帧 drain（到达 → push_agent_reply + 清 thinking；
                    // 超时/断连 → 降级提示）。LLM 调用在后台线程，不阻塞渲染/输入。
                    if data.mode == AppMode::Conversation {
                        drain_reply(data);
                    }

                    // Installer 模式：每帧 drain 装盘进度 channel → ProgressTick 推状态机
                    // （GUI 单线程·写盘在后台线程·此处只搬进度·不阻塞渲染）。
                    if data.mode == AppMode::Installer {
                        drain_install_progress(data);
                        // Complete 步首次到达 → 触发重启（reboot_fired 防每帧重复）。
                        if let Some(st) = &data.installer {
                            if st.step == InstallerStep::Complete && !data.reboot_fired {
                                data.reboot_fired = true;
                                eprintln!("[shell] 安装完成 → 触发重启进入首次配置");
                                if let Some(hook) = data.reboot_hook.as_mut() {
                                    hook();
                                }
                            }
                        }
                    }

                    // 渲染下一帧（按顶层模式分发：首配表单 / 对话主入口 / 装机引导）
                    let frame = match data.mode {
                        AppMode::Firstboot => {
                            let layout =
                                firstboot_layout(&data.firstboot, data.width, data.height);
                            // 同步焦点字段到编辑器（仅焦点变时重载）→ 取光标/选区给渲染。
                            fb_focus_sync(data);
                            let fb_edit = if data.firstboot.focused_field.is_some()
                                && data.firstboot.focused_field == data.fb_loaded_field
                            {
                                Some((
                                    data.fb_input.cursor_char_index(),
                                    data.fb_input.selection_char_range(),
                                ))
                            } else {
                                None
                            };
                            build_frame(
                                &mut data.renderer,
                                &data.firstboot,
                                &layout,
                                data.width,
                                data.height,
                                data.shell.cursor_x,
                                data.shell.cursor_y,
                                &mut data.text,
                                data.hovered_fb.as_ref(),
                                fb_edit,
                                data.context_menu.as_ref().map(|m| (m, data.hovered_menu)),
                            )
                        }
                        AppMode::Conversation => {
                            // librime 候选叠加（组合中才有·先取出 owned·释放 rime 借用）。
                            let overlay = data.rime.as_ref().and_then(|r| r.overlay());
                            // 文本编辑光标/选区（cosmic-text·先取出 owned·释放 conv_input 借用）。
                            let input_edit = Some((
                                data.conv_input.caret_xy().map(|(x, _)| x).unwrap_or(0.0),
                                data.conv_input.selection_x_range(),
                            ));
                            build_frame_conversation(
                                &mut data.renderer,
                                &data.conversation,
                                data.width,
                                data.height,
                                data.shell.cursor_x,
                                data.shell.cursor_y,
                                &mut data.text,
                                data.hovered_conv.as_ref(),
                                overlay,
                                input_edit,
                                data.rime.as_ref().map(|r| r.enabled()),
                                data.context_menu.as_ref().map(|m| (m, data.hovered_menu)),
                            )
                        }
                        AppMode::Dashboard => build_frame_dashboard(
                            &mut data.renderer,
                            &data.dashboard,
                            data.width,
                            data.height,
                            data.shell.cursor_x,
                            data.shell.cursor_y,
                            &mut data.text,
                            data.hovered_dashboard.as_ref(),
                        ),
                        AppMode::Installer => {
                            // installer 状态恒存在（Installer 模式由 new_with_mode 构造时填充）；
                            // 防御性兜底用 welcome 画面，绝不 panic。
                            if let Some(st) = data.installer.as_ref() {
                                build_frame_installer(
                                    &mut data.renderer,
                                    st,
                                    data.width,
                                    data.height,
                                    data.shell.cursor_x,
                                    data.shell.cursor_y,
                                    &mut data.text,
                                    data.hovered_installer.as_ref(),
                                )
                            } else {
                                build_frame_conversation(
                                    &mut data.renderer,
                                    &data.conversation,
                                    data.width,
                                    data.height,
                                    data.shell.cursor_x,
                                    data.shell.cursor_y,
                                    &mut data.text,
                                    None,
                                    None,
                                    None,
                                    None,
                                    None,
                                )
                            }
                        }
                    };
                    match frame {
                        Ok(rgba) => {
                            if let Err(e) = data.drm.queue_flip(&rgba) {
                                data.error = Some(format!("queue_flip 失败: {e}"));
                                data.done = true;
                                return Ok(PostAction::Remove);
                            }
                        }
                        Err(e) => {
                            data.error = Some(format!("渲染失败: {e}"));
                            data.done = true;
                            return Ok(PostAction::Remove);
                        }
                    }

                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| GuiError::DrmInit(format!("insert_source(drm) 失败: {e}")))?;

        // ── 注册 libinput 事件源 ──────────────────────────────────────────────
        loop_handle
            .insert_source(
                Generic::new(input_dup, Interest::READ, Mode::Level),
                |_, _, data: &mut AppData| {
                    let events = data.input.dispatch();
                    for ev in events {
                        match ev {
                            InputEvent::PointerMotion { dx, dy } => {
                                // 相对位移（真鼠标）：累加并钳进屏幕。
                                data.shell.handle_pointer_motion(dx, dy, data.width, data.height);
                                refresh_hover(data);
                                // 对话输入框拖选中 → 扩展选区。
                                if data.conv_dragging
                                    && matches!(data.mode, AppMode::Conversation)
                                {
                                    conv_drag_to(data);
                                }
                                if data.fb_dragging && matches!(data.mode, AppMode::Firstboot) {
                                    fb_drag_to(data);
                                }
                            }
                            InputEvent::PointerMotionAbsolute { x, y } => {
                                // 绝对坐标（VNC/虚拟机 tablet）：直接赋值（已是屏幕像素·不累加），
                                // 让看到的光标位置与命中位置一致（修 VNC 下点不准）。
                                data.shell.cursor_x = x.clamp(0.0, data.width as f64);
                                data.shell.cursor_y = y.clamp(0.0, data.height as f64);
                                refresh_hover(data);
                                if data.conv_dragging
                                    && matches!(data.mode, AppMode::Conversation)
                                {
                                    conv_drag_to(data);
                                }
                                if data.fb_dragging && matches!(data.mode, AppMode::Firstboot) {
                                    fb_drag_to(data);
                                }
                            }
                            InputEvent::PointerButton { button, pressed } => {
                                // ── 右键上下文菜单优先处理（成熟 GUI 复制/剪切/粘贴/全选）──
                                if data.context_menu.is_some() {
                                    // 菜单已开：左键命中项=执行+关；点别处=关。任何按键都消费掉。
                                    if pressed {
                                        let (cx, cy) = (data.shell.cursor_x, data.shell.cursor_y);
                                        let act = data
                                            .context_menu
                                            .as_ref()
                                            .and_then(|m| m.hit_action(cx, cy));
                                        data.context_menu = None;
                                        data.hovered_menu = None;
                                        if button == BTN_LEFT {
                                            if let Some(a) = act {
                                                perform_menu_action(data, a);
                                            }
                                        }
                                        // 菜单关闭：清掉气泡复制暂存（perform 已 take·此处兜底防残留）。
                                        data.menu_bubble_text = None;
                                    }
                                    continue;
                                }
                                if button == BTN_RIGHT && pressed {
                                    open_context_menu(data);
                                    continue;
                                }
                                if button == BTN_LEFT && pressed {
                                    match data.mode {
                                        AppMode::Firstboot => {
                                            // 命中测试（坐标与 draw 同源）
                                            let layout = firstboot_layout(
                                                &data.firstboot, data.width, data.height,
                                            );
                                            let cx = data.shell.cursor_x;
                                            let cy = data.shell.cursor_y;

                                            if let Some(hit) = layout.hit_test(cx, cy) {
                                                eprintln!("[shell] 命中: {:?}", hit);
                                                // InputField 直接设 focused_field，其余转 FirstbootEvent
                                                if let HitElement::InputField(ref field_id) = hit {
                                                    data.firstboot.focused_field =
                                                        Some(field_id.clone());
                                                    // T6：点击聚焦同步键盘焦点（焦点环可见·Tab 接续）。
                                                    data.firstboot.focus = Some(
                                                        super::firstboot::Focusable::InputField(
                                                            field_id.clone(),
                                                        ),
                                                    );
                                                    // 点击定位光标（成熟编辑：把字段值灌进编辑器·光标落点击处·进入拖选态）。
                                                    fb_focus_sync(data);
                                                    let field_x0 = layout
                                                        .input_fields
                                                        .iter()
                                                        .find(|(fid, _, _)| fid == field_id)
                                                        .map(|(_, r, _)| r.x0)
                                                        .unwrap_or(0.0);
                                                    let x = (cx - (field_x0 + 12.0)).max(0.0) as i32;
                                                    {
                                                        let fs = data.text.font_system_mut();
                                                        data.fb_input.click(fs, x, 4);
                                                    }
                                                    data.fb_dragging = true;
                                                } else if let Some(ev) = hit_to_event(&hit) {
                                                    // 选中网络模式 badge 切到 Wi-Fi → 触发扫描（apply 前先记录旧态）。
                                                    let was_wifi = matches!(
                                                        data.firstboot.network,
                                                        super::firstboot::NetworkConfig::Wifi { .. }
                                                    );
                                                    let done = data.firstboot.apply(ev);
                                                    let now_wifi = matches!(
                                                        data.firstboot.network,
                                                        super::firstboot::NetworkConfig::Wifi { .. }
                                                    );
                                                    // 刚切入 Wi-Fi 模式（之前不是）→ 跑一次扫描填列表。
                                                    if now_wifi && !was_wifi {
                                                        trigger_wifi_scan(data);
                                                    }
                                                    if done {
                                                        data.shell.firstboot_done = true;
                                                    }
                                                }
                                            }
                                        }
                                        AppMode::Conversation => {
                                            let cx = data.shell.cursor_x;
                                            let cy = data.shell.cursor_y;
                                            if data.conversation.pending_approval.is_some() {
                                                // 挂起批准：只响应批准/拒绝按钮（输入条已隐）。
                                                match approval_layout(data.width, data.height)
                                                    .hit_test(cx, cy)
                                                {
                                                    Some(ConvHitElement::ApproveButton) => {
                                                        eprintln!("[shell] 命中: 批准按钮");
                                                        data.conversation.focus = Some(
                                                            super::conversation::ConvFocus::ApproveButton,
                                                        );
                                                        approve_pending_via_hook(data);
                                                    }
                                                    Some(ConvHitElement::RejectButton) => {
                                                        eprintln!("[shell] 命中: 拒绝按钮");
                                                        data.conversation.focus = Some(
                                                            super::conversation::ConvFocus::RejectButton,
                                                        );
                                                        reject_pending_via_hook(data);
                                                    }
                                                    _ => {}
                                                }
                                            } else {
                                                match conversation_layout(data.width, data.height)
                                                    .hit_test(cx, cy)
                                                {
                                                    Some(ConvHitElement::SendButton) => {
                                                        // 对话模式：发送按钮（输入框点击 v1 无光标定位语义→忽略）
                                                        eprintln!("[shell] 命中: 发送按钮");
                                                        data.conversation.focus = Some(
                                                            super::conversation::ConvFocus::SendButton,
                                                        );
                                                        submit_conversation_via_hook(data);
                                                    }
                                                    Some(ConvHitElement::DashboardButton) => {
                                                        eprintln!("[shell] 命中: 系统健康入口");
                                                        enter_dashboard(data);
                                                    }
                                                    Some(ConvHitElement::SettingsButton) => {
                                                        eprintln!("[shell] 命中: 设置入口 → 重开首配");
                                                        enter_reconfig(data);
                                                    }
                                                    Some(ConvHitElement::InputBox) => {
                                                        // 点输入框 = 聚焦输入框（焦点环可见·可直接打字）
                                                        data.conversation.focus = Some(
                                                            super::conversation::ConvFocus::InputBox,
                                                        );
                                                        // 点击定位光标（x 相对文字起点·单行 y 落行内）。
                                                        let ib = conversation_layout(
                                                            data.width, data.height,
                                                        )
                                                        .input_box;
                                                        let x = (data.shell.cursor_x
                                                            - (ib.x0 + 14.0))
                                                            .max(0.0)
                                                            as i32;
                                                        // 双击检测：与上次点击间隔 < 400ms → 选词；
                                                        // 否则定位光标并进入拖选态（按住拖动扩选）。
                                                        let now = Instant::now();
                                                        let dbl = data
                                                            .last_input_click
                                                            .map(|t| {
                                                                now.duration_since(t)
                                                                    < Duration::from_millis(400)
                                                            })
                                                            .unwrap_or(false);
                                                        data.last_input_click = Some(now);
                                                        {
                                                            let fs = data.text.font_system_mut();
                                                            if dbl {
                                                                data.conv_input
                                                                    .double_click(fs, x, 4);
                                                            } else {
                                                                data.conv_input.click(fs, x, 4);
                                                            }
                                                        }
                                                        data.conv_dragging = !dbl;
                                                        conv_sync(data);
                                                    }
                                                    Some(ConvHitElement::ImeBadge) => {
                                                        // 点角标切中英（鼠标走·避开 macOS 拦 Ctrl+Space）。
                                                        if let Some(r) = data.rime.as_mut() {
                                                            r.toggle_enabled();
                                                            eprintln!(
                                                                "[shell] 角标点击 输入法切换 → {}",
                                                                if r.enabled() { "中文" } else { "英文" }
                                                            );
                                                        }
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                        AppMode::Installer => {
                                            handle_installer_click(data);
                                        }
                                        AppMode::Dashboard => {
                                            let cx = data.shell.cursor_x;
                                            let cy = data.shell.cursor_y;
                                            if let Some(DashboardHitElement::BackButton) =
                                                dashboard_layout(data.width, data.height)
                                                    .hit_test(cx, cy)
                                            {
                                                eprintln!("[shell] 命中: 返回对话按钮");
                                                data.dashboard.focus =
                                                    Some(super::dashboard::DashboardFocus::BackButton);
                                                exit_dashboard(data);
                                            }
                                        }
                                    }
                                } else if button == BTN_LEFT && !pressed {
                                    // 左键松开：结束拖选（对话 + 首配字段）。
                                    data.conv_dragging = false;
                                    data.fb_dragging = false;
                                }
                            }
                            InputEvent::Keyboard { key, pressed } => {
                                // T6：Shift 修饰键状态在 press/release 都要更新（用于 Shift+Tab）。
                                if key == KEY_LEFTSHIFT || key == KEY_RIGHTSHIFT {
                                    data.shift_down = pressed;
                                    continue;
                                }
                                if key == KEY_LEFTCTRL || key == KEY_RIGHTCTRL {
                                    data.ctrl_down = pressed;
                                    continue;
                                }
                                if !pressed {
                                    continue; // 其余键只处理 key-down
                                }

                                // Ctrl+Space：中英输入法切换（librime·对话主入口·清在途组合）。
                                if data.ctrl_down && key == KEY_SPACE {
                                    if let Some(r) = data.rime.as_mut() {
                                        r.toggle_enabled();
                                        eprintln!(
                                            "[shell] 输入法切换 → {}",
                                            if r.enabled() { "中文" } else { "英文" }
                                        );
                                    }
                                    continue;
                                }

                                match data.mode {
                                    // ── 首配模式：键盘路由到 FirstbootState（现状零改）──
                                    AppMode::Firstboot => {
                                        // 是否在文本输入框（IME 只在输入框拦截字母/候选）。
                                        let on_field = matches!(
                                            data.firstboot.focus,
                                            Some(super::firstboot::Focusable::InputField(_))
                                        );
                                        // 字段焦点时确保编辑器装载了当前字段值（成熟编辑：光标/选区/复制粘贴）。
                                        if on_field {
                                            fb_focus_sync(data);
                                        }
                                        match key {
                                        // ── 字段编辑快捷键 Ctrl+A/C/X/V（仅字段焦点·与对话同款系统剪贴板）──
                                        KEY_A if on_field && data.ctrl_down => {
                                            let fs = data.text.font_system_mut();
                                            data.fb_input.select_all(fs);
                                        }
                                        KEY_C if on_field && data.ctrl_down => {
                                            if let Some(s) = data.fb_input.copy() {
                                                data.clipboard.copy_text(s);
                                            }
                                        }
                                        KEY_X if on_field && data.ctrl_down => {
                                            let cut = {
                                                let fs = data.text.font_system_mut();
                                                data.fb_input.cut(fs)
                                            };
                                            if let Some(s) = cut {
                                                data.clipboard.copy_text(s);
                                            }
                                            fb_commit(data);
                                        }
                                        KEY_V if on_field && data.ctrl_down => {
                                            if let Some(cb) =
                                                data.clipboard.paste_text().map(|s| s.to_string())
                                            {
                                                fb_insert_str(data, &cb);
                                            }
                                        }
                                        // 首配全是 ASCII 配置项·不经 IME（中文输入只在对话界面）。
                                        KEY_ESC => {
                                            let done =
                                                data.firstboot.apply(FirstbootEvent::Escape);
                                            if done { data.shell.firstboot_done = true; }
                                        }
                                        KEY_TAB => {
                                            // Shift+Tab = 反向；Tab = 正向（全元素焦点链）
                                            let ev = if data.shift_down {
                                                FirstbootEvent::TabFocusPrev
                                            } else {
                                                FirstbootEvent::TabFocus
                                            };
                                            let done = data.firstboot.apply(ev);
                                            if done { data.shell.firstboot_done = true; }
                                        }
                                        // 方向键：字段焦点=移光标(Shift 扩选)；否则=选项焦点导航。
                                        KEY_LEFT => {
                                            if on_field {
                                                let sel = data.shift_down;
                                                let fs = data.text.font_system_mut();
                                                data.fb_input.left(fs, sel);
                                            } else {
                                                let done = data.firstboot
                                                    .apply(FirstbootEvent::FocusLeft);
                                                if done { data.shell.firstboot_done = true; }
                                            }
                                        }
                                        KEY_RIGHT => {
                                            if on_field {
                                                let sel = data.shift_down;
                                                let fs = data.text.font_system_mut();
                                                data.fb_input.right(fs, sel);
                                            } else {
                                                let done = data.firstboot
                                                    .apply(FirstbootEvent::FocusRight);
                                                if done { data.shell.firstboot_done = true; }
                                            }
                                        }
                                        KEY_HOME if on_field => {
                                            let sel = data.shift_down;
                                            let fs = data.text.font_system_mut();
                                            data.fb_input.home(fs, sel);
                                        }
                                        KEY_END if on_field => {
                                            let sel = data.shift_down;
                                            let fs = data.text.font_system_mut();
                                            data.fb_input.end(fs, sel);
                                        }
                                        KEY_UP => {
                                            let done = data.firstboot
                                                .apply(FirstbootEvent::FocusLeft);
                                            if done { data.shell.firstboot_done = true; }
                                        }
                                        KEY_DOWN => {
                                            let done = data.firstboot
                                                .apply(FirstbootEvent::FocusRight);
                                            if done { data.shell.firstboot_done = true; }
                                        }
                                        KEY_SPACE => {
                                            // 输入框 → 空格字符（走编辑器·光标处插入）；否则激活焦点。
                                            if on_field {
                                                fb_insert_str(data, " ");
                                            } else {
                                                let done = data
                                                    .firstboot
                                                    .apply(FirstbootEvent::ActivateFocus);
                                                if done { data.shell.firstboot_done = true; }
                                            }
                                        }
                                        KEY_ENTER => {
                                            let ev = if data.firstboot.focus.is_some() {
                                                FirstbootEvent::ActivateFocus
                                            } else {
                                                FirstbootEvent::NextStep
                                            };
                                            let done = data.firstboot.apply(ev);
                                            if done {
                                                data.shell.firstboot_done = true;
                                            }
                                        }
                                        KEY_BACKSPACE => {
                                            // 走编辑器：有选区删选区·否则删光标前一字符（grapheme 安全）。
                                            if on_field {
                                                fb_focus_sync(data);
                                                {
                                                    let fs = data.text.font_system_mut();
                                                    data.fb_input.backspace(fs);
                                                }
                                                fb_commit(data);
                                            }
                                        }
                                        k => {
                                            // 字符键（仅输入框焦点）。首配字段全是 ASCII 配置项
                                            // （网络 IP/SSID/密码、LLM base_url/api_key/模型、AGIN 端点/
                                            // operator 凭据/组织号/token）——一律直通输入，**不经 IME**，
                                            // 避免中文态把 API key/URL 的字母吃成拼音导致输不全。
                                            // 中文输入只在对话界面需要（见 AppMode::Conversation）。
                                            if on_field {
                                                if let Some(ch) =
                                                    keycode_to_char(k, data.shift_down)
                                                {
                                                    fb_insert_str(data, &ch.to_string());
                                                }
                                            }
                                        }
                                        }
                                    },
                                    // ── 对话模式：键盘路由到 ConversationState ──────────
                                    AppMode::Conversation => {
                                        // 中文输入走 librime：先把键喂给引擎，引擎「吃掉」就消费
                                        // （组合中的字母/选词/空格上屏/回车上屏/退格删拼音/翻页等全由
                                        // librime 内部按标准快捷键处理）；引擎没处理（英文态 or 非组合）
                                        // 再按普通键走（Tab 切焦点 / Enter 发送 / Esc / 退格删输入 / 英文直通）。
                                        let rime_on =
                                            data.rime.as_ref().map(|r| r.enabled()).unwrap_or(false);
                                        let keysym = conv_key_to_keysym(key, data.shift_down);
                                        // 真实修饰键 mask 喂给引擎：Ctrl 组合（Ctrl+C/V/A…）引擎
                                        // 不吃、返回 false → 落到下面的快捷键处理；纯字母才进拼音组合。
                                        let mut rime_mask = 0i32;
                                        if data.shift_down { rime_mask |= super::rime::RIME_SHIFT_MASK; }
                                        if data.ctrl_down { rime_mask |= super::rime::RIME_CONTROL_MASK; }
                                        let mut handled = false;
                                        if rime_on {
                                            if let (Some(ks), Some(r)) = (keysym, data.rime.as_mut())
                                            {
                                                handled = r.process_key(ks, rime_mask);
                                                let commit = r.take_commit();
                                                if let Some(commit) = commit {
                                                    conv_insert_str(data, &commit);
                                                }
                                            }
                                        }
                                        if !handled {
                                            use super::conversation::ConvFocus;
                                            match key {
                                                // ── 文本编辑快捷键（Ctrl+A/C/X/V·成熟编辑模型）──
                                                KEY_A if data.ctrl_down => {
                                                    let fs = data.text.font_system_mut();
                                                    data.conv_input.select_all(fs);
                                                    conv_sync(data);
                                                }
                                                KEY_C if data.ctrl_down => {
                                                    if let Some(s) = data.conv_input.copy() {
                                                        data.clipboard.copy_text(s);
                                                    }
                                                }
                                                KEY_X if data.ctrl_down => {
                                                    let cut = {
                                                        let fs = data.text.font_system_mut();
                                                        data.conv_input.cut(fs)
                                                    };
                                                    if let Some(s) = cut {
                                                        data.clipboard.copy_text(s);
                                                    }
                                                    conv_sync(data);
                                                }
                                                KEY_V if data.ctrl_down => {
                                                    if let Some(cb) =
                                                        data.clipboard.paste_text().map(|s| s.to_string())
                                                    {
                                                        conv_insert_str(data, &cb);
                                                    }
                                                }
                                                // ── 光标移动 / 选区（方向键·Shift 扩选·Home/End）──
                                                KEY_LEFT => {
                                                    let sel = data.shift_down;
                                                    let fs = data.text.font_system_mut();
                                                    data.conv_input.left(fs, sel);
                                                }
                                                KEY_RIGHT => {
                                                    let sel = data.shift_down;
                                                    let fs = data.text.font_system_mut();
                                                    data.conv_input.right(fs, sel);
                                                }
                                                KEY_HOME => {
                                                    let sel = data.shift_down;
                                                    let fs = data.text.font_system_mut();
                                                    data.conv_input.home(fs, sel);
                                                }
                                                KEY_END => {
                                                    let sel = data.shift_down;
                                                    let fs = data.text.font_system_mut();
                                                    data.conv_input.end(fs, sel);
                                                }
                                                KEY_ESC => {
                                                    if data.conversation.focus.is_some() {
                                                        data.conversation.focus = None;
                                                    } else {
                                                        eprintln!("[shell] 对话模式 Esc — 退出 shell");
                                                        data.done = true;
                                                    }
                                                }
                                                KEY_TAB => {
                                                    data.conversation.move_focus(!data.shift_down);
                                                }
                                                KEY_BACKSPACE => {
                                                    // 选区存在删选区·否则删光标前一字符（grapheme 安全）。
                                                    let fs = data.text.font_system_mut();
                                                    data.conv_input.backspace(fs);
                                                    conv_sync(data);
                                                }
                                                KEY_ENTER => {
                                                    conversation_activate_focus(data);
                                                    // 提交后 input_buffer 被清空 → 同步清空编辑模型。
                                                    let buf = data.conversation.input_buffer.clone();
                                                    let fs = data.text.font_system_mut();
                                                    data.conv_input.set_text(fs, &buf);
                                                }
                                                KEY_SPACE => {
                                                    match data.conversation.focus {
                                                        Some(ConvFocus::SendButton)
                                                        | Some(ConvFocus::DashboardButton)
                                                        | Some(ConvFocus::ApproveButton)
                                                        | Some(ConvFocus::RejectButton) => {
                                                            conversation_activate_focus(data);
                                                        }
                                                        _ => {
                                                            // 🔴 空格必须走 conv_insert_str（→ conv_input·真正渲染+发送的编辑器），
                                                            // 与其它字符同路；原来写进 conversation.input_buffer 是另一个 buffer，
                                                            // 空格会被丢掉（"search today news"→"searchtodaynews"）。
                                                            conv_insert_str(data, " ");
                                                        }
                                                    }
                                                }
                                                k => {
                                                    // 英文直通（rime 关 / 不可用 / 非中文键）→ 插到光标处。
                                                    if let Some(ch) =
                                                        keycode_to_char(k, data.shift_down)
                                                    {
                                                        conv_insert_str(data, &ch.to_string());
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    // ── 安装器模式：键盘只做导航（Enter=继续 / Esc=返回）──
                                    // 装机引导无文本输入字段（语言/磁盘走点击）；ProgressTick
                                    // 由后台线程驱动·键盘不参与。Progress/Complete 步状态机自身
                                    // 已拦 NextStep/PrevStep，这里无需额外门控。
                                    // ── 系统健康一屏：Esc / Enter = 返回对话（无文本输入）──
                                    AppMode::Dashboard => match key {
                                        KEY_TAB => {
                                            data.dashboard.move_focus(!data.shift_down);
                                        }
                                        // Esc/Enter/Space 一律返回对话（dashboard 唯一动作 = 返回）。
                                        KEY_ESC | KEY_ENTER | KEY_SPACE => {
                                            eprintln!("[shell] dashboard 键盘返回对话");
                                            exit_dashboard(data);
                                        }
                                        _ => {}
                                    },
                                    AppMode::Installer => {
                                        match key {
                                            KEY_TAB => {
                                                if let Some(st) = data.installer.as_mut() {
                                                    st.move_focus(!data.shift_down);
                                                }
                                            }
                                            KEY_UP | KEY_LEFT => {
                                                if let Some(st) = data.installer.as_mut() {
                                                    st.move_focus_in_group(false);
                                                }
                                            }
                                            KEY_DOWN | KEY_RIGHT => {
                                                if let Some(st) = data.installer.as_mut() {
                                                    st.move_focus_in_group(true);
                                                }
                                            }
                                            KEY_ENTER | KEY_SPACE => {
                                                // 有焦点 → 激活该元素（选项 / 按钮）；
                                                // 无焦点 → 沿用「回车即继续」便利语义。
                                                let has_focus = data
                                                    .installer
                                                    .as_ref()
                                                    .map(|s| s.focus.is_some())
                                                    .unwrap_or(false);
                                                if has_focus {
                                                    activate_installer_focus(data);
                                                } else {
                                                    apply_installer_next(data);
                                                }
                                            }
                                            KEY_ESC => {
                                                // Complete 步 Esc = 退出 shell（dry-run/非 root
                                                // 不真重启时给操作者一个收尾出口）；其余步骤 = 返回。
                                                let on_complete = data
                                                    .installer
                                                    .as_ref()
                                                    .map(|s| s.step == InstallerStep::Complete)
                                                    .unwrap_or(false);
                                                if on_complete {
                                                    eprintln!("[shell] 安装器 Complete 步 Esc — 退出 shell");
                                                    data.done = true;
                                                } else if let Some(st) = data.installer.as_mut() {
                                                    st.apply(InstallerEvent::PrevStep);
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| GuiError::DrmInit(format!("insert_source(input) 失败: {e}")))?;

        // ── 注册 libseat 事件源 ───────────────────────────────────────────────
        loop_handle
            .insert_source(
                Generic::new(seat_dup, Interest::READ, Mode::Level),
                |_, _, data: &mut AppData| {
                    if let Err(e) = data.session.dispatch(0) {
                        eprintln!("[shell] seat dispatch 失败: {e}（非致命）");
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| GuiError::DrmInit(format!("insert_source(seat) 失败: {e}")))?;

        eprintln!("[shell] 三个 fd 源注册完成，进入主循环");
        eprintln!("[shell] 鼠标点击按钮 / 点击字段后键盘输入 / Tab 切换焦点 / Enter 下一步");

        // ── 主循环 ────────────────────────────────────────────────────────────
        while !app_data.done {
            // 首配完成 2 秒后切入对话主入口（双模 v1：不退出 shell·data.done 保持 false）
            if let Some(done_at) = app_data.done_at {
                if done_at.elapsed().as_secs_f32() >= 2.0 {
                    // i18n：把首配选定的界面语言沿袭到对话主入口
                    app_data.conversation.locale = app_data.firstboot.locale;
                    app_data.mode = AppMode::Conversation;
                    app_data.done_at = None; // 置回 None 防重复触发
                    eprintln!("[shell] === 模式切换 === Firstboot → Conversation（对话主入口）");
                }
            }
            event_loop
                .dispatch(Duration::from_millis(8), &mut app_data)
                .map_err(|e| GuiError::DrmInit(format!("event_loop.dispatch 失败: {e}")))?;
        }

        if let Some(err) = app_data.error.take() {
            return Err(GuiError::DrmInit(err));
        }

        eprintln!(
            "[shell] === 退出 === 共渲染 {} 帧，用时 {:.1}s",
            app_data.frame_count,
            app_data.start.elapsed().as_secs_f32()
        );

        Ok(())
    }
}

impl GuiShell for AgentXGuiShell {
    /// 启动 compositor + 渲染循环（&mut self 版本·委托占位）。
    ///
    /// 正式路径：`AgentXGuiShell::new()?.run_loop()`（by-value·消耗 self）。
    fn start(&mut self) -> GuiResult<()> {
        Err(GuiError::DrmInit(
            "请使用 AgentXGuiShell::new()?.run_loop() 启动".into(),
        ))
    }

    fn stop(&mut self) -> GuiResult<()> {
        Ok(())
    }

    fn inject_firstboot_event(&mut self, event: FirstbootEvent) -> GuiResult<()> {
        self.firstboot_state.apply(event);
        Ok(())
    }

    fn firstboot_done(&self) -> bool {
        self.firstboot_state.current_step == FirstbootStep::Done
    }
}

// ─── 辅助函数 ────────────────────────────────────────────────────────────────

/// 构建一帧 RGBA（firstboot UI + 光标叠加）（WP-1B：接入 TextRenderer）
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn build_frame(
    renderer: &mut VelloRenderer,
    firstboot: &FirstbootState,
    layout: &FirstbootLayout,
    width: u32,
    height: u32,
    cursor_x: f64,
    cursor_y: f64,
    text: &mut TextRenderer,
    hovered: Option<&HitElement>,
    // 焦点字段文本光标字符下标 + 选区字符区间（按显示串定位·None=不画）。
    fb_edit: Option<(usize, Option<(usize, usize)>)>,
    // 右键上下文菜单（菜单 + hover 项·None=不画）。
    menu: Option<(&super::context_menu::ContextMenu, Option<usize>)>,
) -> GuiResult<Vec<u8>> {
    // 1. 构建 firstboot 场景（使用预计算 layout + TextRenderer + hover 态）。
    // 首配字段全 ASCII·不用 IME（中文输入只在对话界面）·故无候选框。
    let mut scene =
        build_firstboot_scene_with_layout(firstboot, layout, width, height, text, hovered);

    // 1b. 焦点字段光标 + 选区高亮（按显示串字符下标实测·脱敏字段与星号对齐）。
    if let (Some((caret_char, sel_chars)), Some(fid)) = (fb_edit, firstboot.focused_field.as_ref()) {
        let display = super::firstboot_ui::field_display_value_pub(firstboot, fid);
        for (field_id, rect, _) in &layout.input_fields {
            if field_id == fid {
                super::firstboot_ui::draw_fb_input_overlay(
                    &mut scene, text, rect, &display, caret_char, sel_chars,
                );
                break;
            }
        }
    }

    // 1c. 右键上下文菜单（最上层·光标之下）。
    if let Some((m, hov)) = menu {
        m.draw(&mut scene, text, hov);
    }

    // 2. 叠加 Mac 风格光标（黑箭头 + 白描边）
    draw_cursor(&mut scene, cursor_x, cursor_y, width as f64, height as f64);

    // 3. 回读 RGBA 给 DrmBackend
    renderer
        .render_external_scene_rgba(&scene)
        .map_err(|e| GuiError::RenderInit(format!("render_external_scene_rgba 失败: {e}")))
}

/// Mac 风格指针光标：黑色箭头 + 白色描边（双模共用·切换视觉无缝）。
///
/// 箭头以 (cursor_x, cursor_y) 为尖端，向右下展开（经典 macOS 箭头多边形简化版）。
fn draw_cursor(scene: &mut Scene, cursor_x: f64, cursor_y: f64, fw: f64, fh: f64) {
    use vello::kurbo::{BezPath, Stroke};

    // clamp：箭头主体向右下延伸约 12x20px
    let cx = cursor_x.clamp(0.0, fw - 12.0);
    let cy = cursor_y.clamp(0.0, fh - 20.0);

    let mut arrow = BezPath::new();
    arrow.move_to((cx, cy));
    arrow.line_to((cx, cy + 17.0));
    arrow.line_to((cx + 4.0, cy + 13.2));
    arrow.line_to((cx + 6.9, cy + 19.0));
    arrow.line_to((cx + 9.4, cy + 17.7));
    arrow.line_to((cx + 6.6, cy + 12.0));
    arrow.line_to((cx + 11.6, cy + 12.0));
    arrow.close_path();

    // 白描边在下（外圈）·黑箭头在上
    scene.stroke(
        &Stroke::new(2.4),
        Affine::IDENTITY,
        Color::from_rgba8(255, 255, 255, 235),
        None,
        &arrow,
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgba8(20, 20, 22, 255),
        None,
        &arrow,
    );
}

/// 构建一帧对话模式 RGBA（conversation UI + 光标叠加）
///
/// 光标画法与 build_frame 完全一致（draw_cursor 共用·Mac 黑箭头），
/// 双模切换时光标视觉无缝。
#[allow(clippy::too_many_arguments)]
fn build_frame_conversation(
    renderer: &mut VelloRenderer,
    conv_state: &ConversationState,
    width: u32,
    height: u32,
    cursor_x: f64,
    cursor_y: f64,
    text: &mut TextRenderer,
    hovered: Option<&ConvHitElement>,
    ime_overlay: Option<(String, Vec<String>, usize)>,
    // 文本编辑光标/选区（相对文字起点像素·(caret_x, 选区区间)）·None=不画。
    input_edit: Option<(f32, Option<(f32, f32)>)>,
    // 输入法状态角标：None=无引擎不画·Some(true)=中文·Some(false)=英文（Ctrl+Space 切换）。
    ime_state: Option<bool>,
    // 右键上下文菜单（菜单 + hover 项·None=不画）。
    menu: Option<(&super::context_menu::ContextMenu, Option<usize>)>,
) -> GuiResult<Vec<u8>> {
    // 1. 构建对话场景（顶栏/消息气泡/输入条均由 build_conversation_scene 内部渲染）
    let mut scene = build_conversation_scene(conv_state, width, height, text, hovered);

    // 1a. 文本编辑光标 + 选区高亮（cosmic-text 真实位置·支持点击定位/方向键/选区）。
    //     输入框为空时不画（占位提示态·无光标）。
    if let Some((caret_x, sel)) = input_edit {
        if !conv_state.input_buffer.is_empty() {
            super::conversation_ui::draw_input_overlay(&mut scene, width, height, caret_x, sel);
        }
    }

    // 1b. librime 候选框（组合中·画在底部输入条上方·NotoSansSC 渲中文）。
    if let Some((preedit, candidates, highlighted)) = ime_overlay {
        let layout = conversation_layout(width, height);
        let cx = layout.input_box.x0;
        let cy = (layout.input_box.y0 - 52.0).max(8.0);
        super::firstboot_ui::draw_ime_candidates(
            &mut scene,
            text,
            cx,
            cy,
            &preedit,
            &candidates,
            highlighted,
        );
    }

    // 1c. 输入法中/英角标（贴输入框内右上·让 Ctrl+Space 切换可见可知）。
    if let Some(chinese) = ime_state {
        super::conversation_ui::draw_ime_badge(&mut scene, &mut *text, width, height, chinese);
    }

    // 1d. 右键上下文菜单（最上层·光标之下）。
    if let Some((m, hov)) = menu {
        m.draw(&mut scene, text, hov);
    }

    // 2. 叠加 Mac 风格光标（黑箭头 + 白描边·与 build_frame 共用 draw_cursor）
    draw_cursor(&mut scene, cursor_x, cursor_y, width as f64, height as f64);

    // 3. 回读 RGBA 给 DrmBackend
    renderer
        .render_external_scene_rgba(&scene)
        .map_err(|e| GuiError::RenderInit(format!("render_external_scene_rgba 失败: {e}")))
}

/// 构建一帧系统健康一屏 RGBA（dashboard UI + 光标叠加·与 build_frame 共用 draw_cursor）。
#[allow(clippy::too_many_arguments)]
fn build_frame_dashboard(
    renderer: &mut VelloRenderer,
    state: &DashboardState,
    width: u32,
    height: u32,
    cursor_x: f64,
    cursor_y: f64,
    text: &mut TextRenderer,
    hovered: Option<&DashboardHitElement>,
) -> GuiResult<Vec<u8>> {
    let mut scene = build_dashboard_scene(state, width, height, text, hovered);
    draw_cursor(&mut scene, cursor_x, cursor_y, width as f64, height as f64);
    renderer
        .render_external_scene_rgba(&scene)
        .map_err(|e| GuiError::RenderInit(format!("render_external_scene_rgba 失败: {e}")))
}

/// 构建一帧安装器 RGBA（installer UI + 光标叠加·与 build_frame 共用 draw_cursor）。
#[allow(clippy::too_many_arguments)]
fn build_frame_installer(
    renderer: &mut VelloRenderer,
    state: &InstallerState,
    width: u32,
    height: u32,
    cursor_x: f64,
    cursor_y: f64,
    text: &mut TextRenderer,
    hovered: Option<&InstallerHitElement>,
) -> GuiResult<Vec<u8>> {
    let mut scene = build_installer_scene(state, width, height, text, hovered);
    draw_cursor(&mut scene, cursor_x, cursor_y, width as f64, height as f64);
    renderer
        .render_external_scene_rgba(&scene)
        .map_err(|e| GuiError::RenderInit(format!("render_external_scene_rgba 失败: {e}")))
}

/// 按 AppMode 构建一帧（首帧 / queue-flip 初始上屏用·避免非 Firstboot 模式闪首配页）。
///
/// Installer 模式 installer_state 必非空（new_with_mode 已填充）；防御性兜底退回 firstboot 页。
#[allow(clippy::too_many_arguments)]
fn build_frame_for_mode(
    renderer: &mut VelloRenderer,
    mode: AppMode,
    firstboot: &FirstbootState,
    installer_state: Option<&InstallerState>,
    conversation: &ConversationState,
    width: u32,
    height: u32,
    cursor_x: f64,
    cursor_y: f64,
    text: &mut TextRenderer,
) -> GuiResult<Vec<u8>> {
    match mode {
        AppMode::Installer => {
            if let Some(st) = installer_state {
                return build_frame_installer(
                    renderer, st, width, height, cursor_x, cursor_y, text, None,
                );
            }
            // 兜底（不可达）：退回 firstboot 页。
            let layout = firstboot_layout(firstboot, width, height);
            build_frame(renderer, firstboot, &layout, width, height, cursor_x, cursor_y, text, None, None, None)
        }
        AppMode::Conversation => build_frame_conversation(
            renderer, conversation, width, height, cursor_x, cursor_y, text, None, None, None, None,
            None,
        ),
        // 初始模式不会是 Dashboard（只能从 Conversation 切入）；防御性兜底用 unknown 占位渲染。
        AppMode::Dashboard => build_frame_dashboard(
            renderer, &DashboardState::unknown(), width, height, cursor_x, cursor_y, text, None,
        ),
        AppMode::Firstboot => {
            let layout = firstboot_layout(firstboot, width, height);
            build_frame(renderer, firstboot, &layout, width, height, cursor_x, cursor_y, text, None, None, None)
        }
    }
}

/// 读取指定字段的当前文本值（用于退格 / 字符追加）
fn get_field_value(state: &FirstbootState, field_id: &FieldId) -> String {
    use super::firstboot::{IdentityConfig, LlmConfig, NetworkConfig};
    match field_id {
        FieldId::StaticIp => match &state.network {
            NetworkConfig::Static { ip, .. } => ip.clone(),
            _ => String::new(),
        },
        FieldId::StaticPrefixLen => match &state.network {
            NetworkConfig::Static { prefix_len, .. } => prefix_len.to_string(),
            _ => String::new(),
        },
        FieldId::StaticGateway => match &state.network {
            NetworkConfig::Static { gateway, .. } => gateway.clone(),
            _ => String::new(),
        },
        FieldId::StaticDns => match &state.network {
            NetworkConfig::Static { dns, .. } => dns.join(","),
            _ => String::new(),
        },
        FieldId::WifiSsid => match &state.network {
            NetworkConfig::Wifi { ssid, .. } => ssid.clone(),
            _ => String::new(),
        },
        FieldId::WifiPassword => match &state.network {
            NetworkConfig::Wifi { password, .. } => password.clone(),
            _ => String::new(),
        },
        FieldId::LlmBaseUrl => match &state.llm {
            LlmConfig::RemoteApi { base_url, .. } => base_url.clone(),
            _ => String::new(),
        },
        FieldId::LlmApiKey => match &state.llm {
            LlmConfig::RemoteApi { api_key, .. } => api_key.clone(),
            _ => String::new(),
        },
        FieldId::LlmModelId => match &state.llm {
            LlmConfig::RemoteApi { model_id, .. } => model_id.clone(),
            _ => String::new(),
        },
        FieldId::LlmLocalPath => match &state.llm {
            LlmConfig::LocalModel { model_path } => model_path.clone(),
            _ => String::new(),
        },
        FieldId::AginEndpoint => match &state.identity {
            IdentityConfig::RegisterOnline { agin_endpoint, .. } => agin_endpoint.clone(),
            _ => String::new(),
        },
        FieldId::OperatorCredential => match &state.identity {
            IdentityConfig::RegisterOnline { operator_credential, .. } => {
                operator_credential.clone()
            }
            _ => String::new(),
        },
        // 办公套件 gating：组织号 + 许可证 token（身份激活步收集·串 office_gating provision）
        FieldId::OfficeOrgId => match &state.identity {
            IdentityConfig::RegisterOnline { organization_id, .. } => organization_id.clone(),
            _ => String::new(),
        },
        FieldId::OfficeLicenseToken => match &state.identity {
            IdentityConfig::RegisterOnline { office_license_token, .. } => {
                office_license_token.clone()
            }
            _ => String::new(),
        },
        FieldId::NetworkMode
        | FieldId::TimezoneMode
        | FieldId::LlmMode
        | FieldId::LlmProvider
        | FieldId::IdentityMode => String::new(),
    }
}

// ─── 测试（跨平台·macOS cargo check 可运行）──────────────────────────────────

#[cfg(test)]
mod tests {
    use super::super::firstboot::{
        FieldId, FirstbootEvent, FirstbootState, FirstbootStep, LlmConfig, NetworkConfig,
    };

    #[test]
    fn apply_next_step_dhcp_progresses() {
        let mut state = FirstbootState::default();
        // DHCP 默认 · 验证通过
        let done = state.apply(FirstbootEvent::NextStep);
        assert!(!done);
        assert_eq!(state.current_step, FirstbootStep::LlmSetup);
    }

    #[test]
    fn apply_static_ip_empty_blocks_next() {
        let mut state = FirstbootState {
            network: NetworkConfig::Static {
                ip: "".into(),
                prefix_len: 24,
                gateway: "192.168.1.1".into(),
                dns: vec![],
            },
            ..Default::default()
        };
        let done = state.apply(FirstbootEvent::NextStep);
        assert!(!done);
        assert_eq!(state.current_step, FirstbootStep::NetworkSetup);
        assert!(!state.validation_errors.is_empty());
    }

    #[test]
    fn apply_prev_step_goes_back() {
        let mut state = FirstbootState {
            current_step: FirstbootStep::LlmSetup,
            ..Default::default()
        };
        state.apply(FirstbootEvent::PrevStep);
        assert_eq!(state.current_step, FirstbootStep::NetworkSetup);
    }

    #[test]
    fn apply_skip_only_at_identity() {
        let mut state = FirstbootState::default();
        state.apply(FirstbootEvent::Skip);
        assert_eq!(state.current_step, FirstbootStep::NetworkSetup); // Step1 skip 无效

        state.current_step = FirstbootStep::IdentityActivation;
        let done = state.apply(FirstbootEvent::Skip);
        assert!(done);
        assert_eq!(state.current_step, FirstbootStep::Done);
    }

    #[test]
    fn apply_text_input_updates_field() {
        let mut state = FirstbootState {
            network: NetworkConfig::Static {
                ip: "".into(),
                prefix_len: 24,
                gateway: "192.168.1.1".into(),
                dns: vec![],
            },
            ..Default::default()
        };
        state.apply(FirstbootEvent::TextInput {
            field_id: FieldId::StaticIp,
            value: "10.0.0.1".into(),
        });
        if let NetworkConfig::Static { ip, .. } = &state.network {
            assert_eq!(ip, "10.0.0.1");
        } else {
            panic!("network 应为 Static");
        }
    }

    #[test]
    fn tab_focus_reaches_fields_after_badges() {
        // T6：焦点链先 3 个网络模式 badge，再到输入字段。Static 模式 Tab 第 4 次到 StaticIp。
        let mut state = FirstbootState {
            network: NetworkConfig::Static {
                ip: "1.2.3.4".into(),
                prefix_len: 24,
                gateway: "1.2.3.1".into(),
                dns: vec![],
            },
            ..Default::default()
        };
        assert!(state.focused_field.is_none());
        for _ in 0..4 {
            state.apply(FirstbootEvent::TabFocus);
        }
        assert_eq!(state.focused_field, Some(FieldId::StaticIp));
        state.apply(FirstbootEvent::TabFocus);
        assert_eq!(state.focused_field, Some(FieldId::StaticPrefixLen));
    }

    #[test]
    fn full_flow_dhcp_skip_llm_offline() {
        let mut state = FirstbootState::default();
        let done = state.apply(FirstbootEvent::NextStep);
        assert!(!done);
        assert_eq!(state.current_step, FirstbootStep::LlmSetup);
        // LLM SkipForNow → Next
        let done = state.apply(FirstbootEvent::NextStep);
        assert!(!done);
        assert_eq!(state.current_step, FirstbootStep::IdentityActivation);
        // Skip 身份
        let done = state.apply(FirstbootEvent::Skip);
        assert!(done);
        assert_eq!(state.current_step, FirstbootStep::Done);
    }

    #[test]
    fn option_select_switches_network_mode() {
        let mut state = FirstbootState::default();
        // 默认 DHCP → 切换到 Static
        state.apply(FirstbootEvent::OptionSelect {
            field_id: FieldId::NetworkMode,
            option_index: 1,
        });
        assert!(matches!(state.network, NetworkConfig::Static { .. }));
        // 切换到 Wifi
        state.apply(FirstbootEvent::OptionSelect {
            field_id: FieldId::NetworkMode,
            option_index: 2,
        });
        assert!(matches!(state.network, NetworkConfig::Wifi { .. }));
    }
}
