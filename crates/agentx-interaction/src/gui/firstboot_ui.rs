//! firstboot 首配 UI 场景构建（vello 场景·Linux-only）
//!
//! WP-1A：用 FirstbootState 数据模型驱动 vello Scene 构建。
//! 零网络·零 LLM·纯本地渲染。
//!
//! WP-3（批次3）：提取 FirstbootLayout 结构体——draw 和 hit-test 共用同一套坐标，
//! 彻底杜绝「画在哪 ≠ 点在哪」的漂移问题。
//!
//! WP-1B：接入 TextRenderer 多语言真文字渲染。
//! 中文文案集中在本文件底部：step_title() / step_label() / field_label() 等。
//!
//! G2（坐标唯一源收口）：FirstbootLayout 扩展为唯一布局源——标题区/步骤指示器/
//! 节标题/信息条/badge/按钮/输入字段的几何公式只在 firstboot_layout() 计算一次，
//! draw 侧全部消费 layout 矩形，不再二次抄公式。
//!
//! G3（Mac 视觉精修）：浅灰画布 + 白卡软阴影 + 系统蓝/系统绿调色板；
//! 所有文字改用 TextRenderer 真实测宽（draw_text_centered / draw_text_in_box），
//! 删除全部 chars().count()*N 估算式居中。

use vello::{
    kurbo::{Affine, Circle, Rect, RoundedRect, Stroke},
    peniko::{Color, Fill},
    Scene,
};

use super::firstboot::{
    FieldId, Focusable, FirstbootState, FirstbootStep, IdentityConfig, LlmConfig, NetworkConfig,
    WifiNetwork, COMMON_TIMEZONES, LLM_PROVIDER_PRESETS, LLM_PROVIDER_CUSTOM_INDEX,
};
use super::i18n::{t, Locale, MsgKey};
use super::style;
use super::text::{FontWeight, HAlign, TextRenderer, TEXT_MUTED, TEXT_PRIMARY, TEXT_WHITE};

// ─── 命中测试矩形 ─────────────────────────────────────────────────────────

/// 简单矩形（用于命中测试·与 vello Rect 语义一致）
#[derive(Debug, Clone, Copy)]
pub struct HitRect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl HitRect {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0, y0, x1, y1 }
    }
    /// 判断点 (px, py) 是否在矩形内
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x0 && px <= self.x1 && py >= self.y0 && py <= self.y1
    }
}

// ─── T6 键盘焦点环（Mac 风蓝色描边 + 外发光·全 GUI 共用）────────────────────

/// Mac 系统焦点环蓝 rgb(0,122,255)（与 ACCENT_BLUE 同色·焦点专用入口名）。
pub const FOCUS_RING_BLUE: Color = Color::from_rgba8(0, 122, 255, 255);
/// 焦点外发光（系统蓝低透明·画在描边外圈营造 Mac focus glow）。
pub const FOCUS_GLOW_BLUE: Color = Color::from_rgba8(0, 122, 255, 64);

/// 在给定矩形外缘画 Mac 风键盘焦点环（外发光柔边 + 2.5px 蓝色描边）。
///
/// 全 GUI 共用（firstboot/installer/conversation/dashboard 焦点环视觉统一）。
/// 焦点环略向外扩 3px，不遮挡元素自身内容；走现有 scene.stroke 范式（与 draw_cursor 一致）。
///
/// # 参数
/// - `rect`：被聚焦元素的命中矩形
/// - `radius`：焦点环圆角（应略大于元素自身圆角·视觉包裹）
pub fn draw_focus_ring(scene: &mut Scene, rect: &HitRect, radius: f64) {
    // 外发光：更宽更淡的描边在外圈（柔和 Mac focus glow）
    let glow = RoundedRect::new(rect.x0 - 3.0, rect.y0 - 3.0, rect.x1 + 3.0, rect.y1 + 3.0, radius + 3.0);
    scene.stroke(&Stroke::new(4.5), Affine::IDENTITY, FOCUS_GLOW_BLUE, None, &glow);
    // 实焦点环：2.5px 系统蓝描边贴元素外缘
    let ring = RoundedRect::new(rect.x0 - 2.0, rect.y0 - 2.0, rect.x1 + 2.0, rect.y1 + 2.0, radius + 2.0);
    scene.stroke(&Stroke::new(2.5), Affine::IDENTITY, FOCUS_RING_BLUE, None, &ring);
}

// ─── 可交互元素标识 ────────────────────────────────────────────────────────

/// 当前步骤可命中的交互元素（命中测试结果）
#[derive(Debug, Clone, PartialEq)]
pub enum HitElement {
    /// 「下一步」按钮
    NextButton,
    /// 「上一步」按钮
    PrevButton,
    /// 「完成配置」按钮（Step 3）
    FinishButton,
    /// 「跳过」按钮（Step 3）
    SkipButton,
    /// 网络模式 badge（0=DHCP 1=Static 2=WiFi）
    NetworkModeBadge(usize),
    /// LLM 模式 badge（0=Remote 1=Local 2=Skip）
    LlmModeBadge(usize),
    /// LLM 厂商预设 badge（index = LLM_PROVIDER_PRESETS 下标）
    LlmProviderBadge(usize),
    /// 身份模式 badge（0=Register 1=Offline）
    IdentityModeBadge(usize),
    /// 时区候选 badge（Step 1·index = COMMON_TIMEZONES 下标）
    TimezoneModeBadge(usize),
    /// Wi-Fi 扫描列表中的一行（下标对应 state.wifi_scan）
    WifiScanRow(usize),
    /// 输入字段
    InputField(FieldId),
}

// ─── 布局结构体（draw 和 hit-test 唯一坐标来源）─────────────────────────────

/// 步骤指示器布局（三个圆心 x + 圆心 y + 半径 + 圆下标签顶部 y）
pub struct StepIndicatorLayout {
    /// 两步圆心 x 坐标（网络/模型·身份步已砍）
    pub xs: [f64; 2],
    /// 圆心 y 坐标
    pub center_y: f64,
    /// 步骤圆半径
    pub radius: f64,
    /// 圆下方步骤标签的文字顶部 y
    pub label_top_y: f64,
}

/// 当前帧的完整布局信息（draw 函数消费它绘制·hit-test 函数消费它判断命中）。
///
/// 所有坐标都由 `firstboot_layout()` 集中计算一次，确保「画在哪 = 点在哪」。
pub struct FirstbootLayout {
    // ── 卡片边界
    pub card: CardBounds,

    // ── 标题区（品牌标题 + 步骤副标题·水平居中）
    pub title_center_x: f64,
    /// 品牌标题文字顶部 y
    pub title_top_y: f64,
    /// 步骤副标题文字顶部 y
    pub subtitle_top_y: f64,

    // ── 三步指示器
    pub step_indicator: StepIndicatorLayout,

    // ── 节标题（「网络配置」等）位置 (x, 文字顶部 y)
    pub section_title_pos: (f64, f64),

    // ── 信息条（DHCP/暂跳过/离线三种无输入字段模式·仅此时为 Some）
    pub info_bar: Option<HitRect>,

    // ── 按钮（当前步骤可见的按钮）
    pub next_button: Option<HitRect>,
    pub prev_button: Option<HitRect>,
    pub finish_button: Option<HitRect>,
    pub skip_button: Option<HitRect>,

    // ── 模式 badge（仅当前步骤的列表非空）
    pub network_mode_badges: Vec<HitRect>,  // Step 1: 3 badges
    pub llm_mode_badges: Vec<HitRect>,      // Step 2: 3 badges
    /// Step 2 厂商预设 badge（LlmSetup + RemoteApi 模式下非空·LLM_PROVIDER_PRESETS 顺序）
    pub llm_provider_badges: Vec<HitRect>,
    pub identity_mode_badges: Vec<HitRect>, // Step 3: 2 badges
    /// Step 1 时区候选 badge（COMMON_TIMEZONES·两行 wrap·网络内容下方）
    pub timezone_mode_badges: Vec<HitRect>,
    /// 时区节小标题文字顶部 (x, y)（仅 Step 1 为 Some）
    pub timezone_label_pos: Option<(f64, f64)>,

    // ── 输入字段（FieldId + 输入框矩形 + 标签顶部 y·当前步骤可见字段）
    pub input_fields: Vec<(FieldId, HitRect, f64)>,

    // ── Wi-Fi 扫描列表行（仅 NetworkSetup + Wi-Fi 模式有扫描结果时非空·按 state.wifi_scan 顺序）
    pub wifi_scan_rows: Vec<HitRect>,
    /// Wi-Fi 扫描列表标题/状态条矩形（「选择网络」/「扫描中…」/「未发现」提示·仅 Wi-Fi 模式 Some）
    pub wifi_scan_header: Option<HitRect>,
}

impl FirstbootLayout {
    /// 命中测试：给定屏幕坐标 (px, py)，返回命中的交互元素（如有）。
    pub fn hit_test(&self, px: f64, py: f64) -> Option<HitElement> {
        // 按钮优先级最高
        if let Some(r) = &self.next_button {
            if r.contains(px, py) { return Some(HitElement::NextButton); }
        }
        if let Some(r) = &self.prev_button {
            if r.contains(px, py) { return Some(HitElement::PrevButton); }
        }
        if let Some(r) = &self.finish_button {
            if r.contains(px, py) { return Some(HitElement::FinishButton); }
        }
        if let Some(r) = &self.skip_button {
            if r.contains(px, py) { return Some(HitElement::SkipButton); }
        }

        // 模式 badge
        for (i, r) in self.network_mode_badges.iter().enumerate() {
            if r.contains(px, py) { return Some(HitElement::NetworkModeBadge(i)); }
        }
        for (i, r) in self.llm_mode_badges.iter().enumerate() {
            if r.contains(px, py) { return Some(HitElement::LlmModeBadge(i)); }
        }
        for (i, r) in self.llm_provider_badges.iter().enumerate() {
            if r.contains(px, py) { return Some(HitElement::LlmProviderBadge(i)); }
        }
        for (i, r) in self.identity_mode_badges.iter().enumerate() {
            if r.contains(px, py) { return Some(HitElement::IdentityModeBadge(i)); }
        }

        for (i, r) in self.timezone_mode_badges.iter().enumerate() {
            if r.contains(px, py) { return Some(HitElement::TimezoneModeBadge(i)); }
        }

        // Wi-Fi 扫描列表行（在输入字段之上·点选填 SSID）
        for (i, r) in self.wifi_scan_rows.iter().enumerate() {
            if r.contains(px, py) { return Some(HitElement::WifiScanRow(i)); }
        }

        // 输入字段
        for (field_id, r, _label_top_y) in &self.input_fields {
            if r.contains(px, py) {
                return Some(HitElement::InputField(field_id.clone()));
            }
        }

        None
    }
}

// ─── 布局计算（唯一坐标源）────────────────────────────────────────────────

/// 计算当前帧的完整布局。
///
/// 这是 draw 和 hit-test 的唯一坐标来源——两者都调用此函数，不各自算一套。
/// badge / 按钮 / 输入字段的几何公式只允许出现在本函数（及 input_field_rect）里。
pub fn firstboot_layout(state: &FirstbootState, width: u32, height: u32) -> FirstbootLayout {
    let w = width as f64;
    let h = height as f64;
    let card = CardBounds::compute(w, h);
    let cx = card.cx;
    let x0 = card.content_x0();
    let x1 = card.content_x1();
    let content_w = card.content_width();

    // ── 标题区（品牌标题 28px + 步骤副标题 16px·真实测宽居中）
    let title_center_x = cx;
    let title_top_y = card.y0 + 36.0;
    let subtitle_top_y = card.y0 + 76.0;

    // ── 三步指示器（圆心 y / 半径 / 三圆心 x / 圆下标签顶部 y）
    let ind_center_y = card.y0 + 128.0;
    let ind_spacing = content_w * 0.28; // 步骤圆之间水平间距
    let step_indicator = StepIndicatorLayout {
        xs: [cx - ind_spacing / 2.0, cx + ind_spacing / 2.0],
        center_y: ind_center_y,
        radius: 10.0,
        label_top_y: ind_center_y + 18.0,
    };

    // ── 表单区起始 y + 节标题位置（指示器标签底≈y0+158 → 节标题 y0+176 → badge y0+210·各留净空）
    let form_top = card.y0 + 210.0;
    let section_title_pos = (x0, form_top - 34.0);

    // ── 按钮行 y 坐标（距卡底 66px·给 skip 幽灵按钮留出底边距）
    let btn_y = card.y1 - 66.0;
    let btn_h = 44.0;

    // ── 按钮矩形（按钮几何唯一公式）
    let next_btn_w = 140.0;
    let next_bx0 = cx + 10.0;
    let next_rect = HitRect::new(next_bx0, btn_y, next_bx0 + next_btn_w, btn_y + btn_h);

    let prev_btn_w = 100.0;
    let prev_bx0 = cx - 10.0 - prev_btn_w;
    let prev_rect = HitRect::new(prev_bx0, btn_y, prev_bx0 + prev_btn_w, btn_y + btn_h);

    // finish 与 next 位置相同（Step 3 用）
    let finish_rect = HitRect::new(next_bx0, btn_y, next_bx0 + next_btn_w, btn_y + btn_h);

    // skip 幽灵按钮（在按钮行下方居中·极小）
    let skip_w = 100.0;
    let skip_y = btn_y + 50.0;
    let skip_rect = HitRect::new(cx - skip_w / 2.0, skip_y, cx + skip_w / 2.0, skip_y + 16.0);

    // ── 模式 badge 行（badge 几何唯一公式·闭包只在本函数内调用）
    let badge_h = 34.0;
    let badge_y = form_top;

    // 三选 badge（网络步 / LLM 步共用同一公式）
    let badge_row3 = || -> Vec<HitRect> {
        let badge_w = content_w / 3.5;
        let badge_gap = (content_w - badge_w * 3.0) / 2.0;
        (0..3usize)
            .map(|i| {
                let bx0 = x0 + (badge_w + badge_gap) * i as f64;
                HitRect::new(bx0, badge_y, bx0 + badge_w, badge_y + badge_h)
            })
            .collect()
    };

    // 双选 badge（身份步·整行居中排布）
    let badge_row2 = || -> Vec<HitRect> {
        let badge_w = content_w * 0.42;
        let badge_gap = content_w * 0.08;
        let total = badge_w * 2.0 + badge_gap;
        (0..2usize)
            .map(|i| {
                let bx0 = x0 + (content_w - total) / 2.0 + (badge_w + badge_gap) * i as f64;
                HitRect::new(bx0, badge_y, bx0 + badge_w, badge_y + badge_h)
            })
            .collect()
    };

    // ── 输入字段区（badge 行下方 16px 起·58px 纵向节奏·紧凑 Mac 密度）
    let fields_top = badge_y + badge_h + 16.0;
    let row_pitch = 58.0;
    let info_bar_h = 48.0;

    // 按当前步骤填充：badge 列表 + 输入字段（含标签顶部 y）+ 信息条
    let mut network_mode_badges = Vec::new();
    let mut llm_mode_badges = Vec::new();
    let mut llm_provider_badges: Vec<HitRect> = Vec::new();
    let mut identity_mode_badges = Vec::new();
    let mut timezone_mode_badges: Vec<HitRect> = Vec::new();
    let mut timezone_label_pos: Option<(f64, f64)> = None;
    let mut input_fields: Vec<(FieldId, HitRect, f64)> = Vec::new();
    let mut info_bar = None;
    let mut wifi_scan_rows: Vec<HitRect> = Vec::new();
    let mut wifi_scan_header: Option<HitRect> = None;

    match state.current_step {
        FirstbootStep::NetworkSetup => {
            network_mode_badges = badge_row3();
            match &state.network {
                // 静态 IP 4 字段·双列紧凑排布（Mac 式）：
                //   行1 = IP 地址(左 62%) + 前缀长度(右 34%)
                //   行2 = 默认网关(左 48%) + DNS(右 48%)
                NetworkConfig::Static { .. } => {
                    let r1 = fields_top;
                    let r2 = fields_top + row_pitch;
                    let ip_x1 = x0 + content_w * 0.62;
                    let pfx_x0 = x1 - content_w * 0.34;
                    let gw_x1 = x0 + content_w * 0.48;
                    let dns_x0 = x1 - content_w * 0.48;
                    input_fields.push((FieldId::StaticIp, input_field_rect(x0, ip_x1, r1), r1));
                    input_fields.push((FieldId::StaticPrefixLen, input_field_rect(pfx_x0, x1, r1), r1));
                    input_fields.push((FieldId::StaticGateway, input_field_rect(x0, gw_x1, r2), r2));
                    input_fields.push((FieldId::StaticDns, input_field_rect(dns_x0, x1, r2), r2));
                }
                NetworkConfig::Wifi { .. } => {
                    // Wi-Fi 布局：扫描列表（标题条 + 最多 N 行可选 SSID）在上，
                    // SSID/密码输入字段在下（扫描列表选中即填 SSID·也可手动改）。
                    let header_h = 22.0;
                    wifi_scan_header = Some(HitRect::new(x0, fields_top, x1, fields_top + header_h));

                    // 扫描行：单行高 34·行距 38·最多展示 3 行（卡片高度有限·更多靠手动输入）。
                    let scan_row_h = 34.0;
                    let scan_pitch = 38.0;
                    let list_top = fields_top + header_h + 6.0;
                    let max_rows = 3usize;
                    let shown = state.wifi_scan.len().min(max_rows);
                    for i in 0..shown {
                        let ry = list_top + scan_pitch * i as f64;
                        wifi_scan_rows.push(HitRect::new(x0, ry, x1, ry + scan_row_h));
                    }

                    // 输入字段起点：列表区（标题 + 已展示行）下方 14px。
                    let fields_start = list_top + scan_pitch * shown as f64 + 14.0;
                    let ids = [FieldId::WifiSsid, FieldId::WifiPassword];
                    for (row, id) in ids.into_iter().enumerate() {
                        let row_y = fields_start + row_pitch * row as f64;
                        input_fields.push((id, input_field_rect(x0, x1, row_y), row_y));
                    }
                }
                // DHCP 无输入字段 → 信息条
                NetworkConfig::Dhcp => {
                    info_bar = Some(HitRect::new(x0, fields_top, x1, fields_top + info_bar_h));
                }
            }

            // ── 时区候选 badge（网络内容下方·节小标题 + COMMON_TIMEZONES 网格）──
            let net_content_bottom = match &state.network {
                NetworkConfig::Dhcp => fields_top + info_bar_h,
                NetworkConfig::Static { .. } => fields_top + row_pitch * 2.0,
                NetworkConfig::Wifi { .. } => fields_top + row_pitch * 2.0,
            };
            let tz_label_top = net_content_bottom + 18.0;
            timezone_label_pos = Some((x0, tz_label_top));
            let tz_grid_top = tz_label_top + 24.0;
            let cols = 4usize;
            let tz_gap = 10.0;
            let tz_badge_w = (content_w - tz_gap * (cols as f64 - 1.0)) / cols as f64;
            for i in 0..COMMON_TIMEZONES.len() {
                let col = i % cols;
                let row = i / cols;
                let bx0 = x0 + (tz_badge_w + tz_gap) * col as f64;
                let by0 = tz_grid_top + (badge_h + tz_gap) * row as f64;
                timezone_mode_badges.push(HitRect::new(bx0, by0, bx0 + tz_badge_w, by0 + badge_h));
            }
        }
        FirstbootStep::LlmSetup => {
            llm_mode_badges = badge_row3();
            match &state.llm {
                // 远端 API：厂商预设 badge 行（两行 wrap·按 LLM_PROVIDER_PRESETS 顺序）
                // + API key（整行）+ 模型 ID（右 38%）+ 自定义时额外显示 Base URL（整行首行）
                LlmConfig::RemoteApi { provider_index, .. } => {
                    // ── 厂商预设 badge 网格（badge 行下方·两列紧凑排布）
                    let provider_cols = 3usize; // 每行 3 个厂商 badge
                    let prov_gap = 10.0;
                    let prov_badge_w = (content_w - prov_gap * (provider_cols as f64 - 1.0)) / provider_cols as f64;
                    let prov_badge_h = 34.0;
                    let prov_grid_top = fields_top;
                    let prov_count = LLM_PROVIDER_PRESETS.len();
                    for i in 0..prov_count {
                        let col = i % provider_cols;
                        let row = i / provider_cols;
                        let bx0 = x0 + (prov_badge_w + prov_gap) * col as f64;
                        let by0 = prov_grid_top + (prov_badge_h + prov_gap) * row as f64;
                        llm_provider_badges.push(HitRect::new(bx0, by0, bx0 + prov_badge_w, by0 + prov_badge_h));
                    }
                    let prov_rows = (prov_count + provider_cols - 1) / provider_cols;
                    let prov_grid_bottom = prov_grid_top + (prov_badge_h + prov_gap) * prov_rows as f64;

                    // ── 输入字段（厂商 badge 下方 12px 起）
                    let is_custom = *provider_index == LLM_PROVIDER_CUSTOM_INDEX;
                    let field_start = prov_grid_bottom + 12.0;
                    let key_x1 = x0 + content_w * 0.58;
                    let model_x0 = x1 - content_w * 0.38;
                    if is_custom {
                        // 自定义：行1 = Base URL 整行；行2 = API key(左 58%) + 模型(右 38%)
                        let r1 = field_start;
                        let r2 = field_start + row_pitch;
                        input_fields.push((FieldId::LlmBaseUrl, input_field_rect(x0, x1, r1), r1));
                        input_fields.push((FieldId::LlmApiKey, input_field_rect(x0, key_x1, r2), r2));
                        input_fields.push((FieldId::LlmModelId, input_field_rect(model_x0, x1, r2), r2));
                    } else {
                        // 预设厂商：仅 API key（整行）+ 模型 ID（右 38%）同行
                        let r1 = field_start;
                        input_fields.push((FieldId::LlmApiKey, input_field_rect(x0, key_x1, r1), r1));
                        input_fields.push((FieldId::LlmModelId, input_field_rect(model_x0, x1, r1), r1));
                    }
                }
                LlmConfig::LocalModel { .. } => {
                    let row_y = fields_top;
                    input_fields.push((FieldId::LlmLocalPath, input_field_rect(x0, x1, row_y), row_y));
                }
                // 暂跳过无输入字段 → 信息条
                LlmConfig::SkipForNow => {
                    info_bar = Some(HitRect::new(x0, fields_top, x1, fields_top + info_bar_h));
                }
            }
        }
        FirstbootStep::IdentityActivation => {
            identity_mode_badges = badge_row2();
            match &state.identity {
                IdentityConfig::RegisterOnline { .. } => {
                    // RegisterOnline 布局（上→下）：
                    //   锚显示区（只读·占一行节奏高度）
                    //   行1 = AGIN 端点（整行）
                    //   行2 = operator 凭据（整行）
                    //   行3 = 组织号（左 48%）+ 许可证 token（右 48%）
                    // anchor 区：badge 下方 fields_top 处，高 = 锚标签 13px + 锚值 24px + 间隙 = 约 44px
                    // 之后 input 区从 fields_top + anchor_zone_h 起排
                    let anchor_zone_h = 46.0; // 标签 13 + gap 4 + 锚值 24 + 底部余白 5
                    let r1 = fields_top + anchor_zone_h;
                    let r2 = r1 + row_pitch;
                    let r3 = r1 + row_pitch * 2.0;
                    let org_x1 = x0 + content_w * 0.48;
                    let tok_x0 = x1 - content_w * 0.48;
                    input_fields.push((FieldId::AginEndpoint, input_field_rect(x0, x1, r1), r1));
                    input_fields.push((FieldId::OperatorCredential, input_field_rect(x0, x1, r2), r2));
                    input_fields.push((FieldId::OfficeOrgId, input_field_rect(x0, org_x1, r3), r3));
                    input_fields.push((FieldId::OfficeLicenseToken, input_field_rect(tok_x0, x1, r3), r3));
                }
                // 离线模式无输入字段 → 信息条
                IdentityConfig::OfflineMode => {
                    info_bar = Some(HitRect::new(x0, fields_top, x1, fields_top + info_bar_h));
                }
            }
        }
        FirstbootStep::Done => {}
    }

    // ── 根据当前步骤决定哪些按钮可见
    let (next_button, prev_button, finish_button, skip_button) = match state.current_step {
        FirstbootStep::NetworkSetup => {
            (Some(next_rect), None, None, None)
        }
        // 模型步现在是最后一个配置步（身份步已砍）→ 显示「完成配置」按钮。
        FirstbootStep::LlmSetup => {
            (None, Some(prev_rect), Some(finish_rect), None)
        }
        FirstbootStep::IdentityActivation => {
            (None, Some(prev_rect), Some(finish_rect), Some(skip_rect))
        }
        FirstbootStep::Done => {
            (None, None, None, None)
        }
    };

    FirstbootLayout {
        card,
        title_center_x,
        title_top_y,
        subtitle_top_y,
        step_indicator,
        section_title_pos,
        info_bar,
        next_button,
        prev_button,
        finish_button,
        skip_button,
        network_mode_badges,
        llm_mode_badges,
        llm_provider_badges,
        identity_mode_badges,
        timezone_mode_badges,
        timezone_label_pos,
        input_fields,
        wifi_scan_rows,
        wifi_scan_header,
    }
}

/// 计算输入框的命中矩形（标签/输入框纵向公式唯一所在地）
///
/// label_h = 13, gap = 3, input_h = 36（紧凑 Mac 密度·行距 58 由 layout 排）
/// → 输入框实际范围 = (x0, y+16, x1, y+16+36)；标签顶部 y 即行起点 y（由调用方一并入列）
fn input_field_rect(x0: f64, x1: f64, y: f64) -> HitRect {
    let label_h = 13.0;
    let gap = 3.0;
    let input_h = 36.0;
    HitRect::new(x0, y + label_h + gap, x1, y + label_h + gap + input_h)
}

/// 公开字段显示值（脱敏后·shell 层焦点字段 overlay 定位光标用）。
pub fn field_display_value_pub(state: &FirstbootState, field_id: &FieldId) -> String {
    get_field_display_value(state, field_id)
}

/// 焦点字段的文本光标 + 选区高亮（成熟编辑器视觉·与字段值同起点 rect.x0+12·垂直居中）。
///
/// 关键：光标/选区位置按**显示串**（脱敏字段=星号·明文字段=原文）的字符下标实测，
/// 与场景里左对齐绘制的字段值天然对齐——脱敏字段绝不能用真实文本像素定位（字宽不同会错位）。
pub fn draw_fb_input_overlay(
    scene: &mut Scene,
    text: &mut TextRenderer,
    field_rect: &HitRect,
    display: &str,
    caret_char: usize,
    sel_chars: Option<(usize, usize)>,
) {
    let text_x = field_rect.x0 + 12.0;
    let cy = (field_rect.y0 + field_rect.y1) / 2.0;
    // 显示串前 n 个字符的像素宽（与字段值同字号 14·同字体）。
    let prefix_w = |text: &mut TextRenderer, n: usize| -> f64 {
        let s: String = display.chars().take(n).collect();
        if s.is_empty() {
            0.0
        } else {
            text.measure(&s, 14.0).width
        }
    };
    let sel_blue = Color::from_rgba8(0, 122, 255, 70);
    if let Some((a, b)) = sel_chars {
        let ax = prefix_w(text, a);
        let bx = prefix_w(text, b);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            sel_blue,
            None,
            &Rect::new(text_x + ax, cy - 9.0, text_x + bx, cy + 9.0),
        );
    }
    let cx = text_x + prefix_w(text, caret_char);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        TEXT_PRIMARY,
        None,
        &Rect::new(cx, cy - 9.0, cx + 2.0, cy + 9.0),
    );
}

// ─── Mac 调色板 ───────────────────────────────────────────────────────────

/// 全屏画布底色·Mac 浅灰 rgb(242,242,247)
const BG_CANVAS: Color = Color::from_rgba8(242, 242, 247, 255);

/// 卡片白 rgb(255,255,255)
const CARD_WHITE: Color = Color::from_rgba8(255, 255, 255, 255);

/// 强调蓝·Mac 系统蓝 rgb(0,122,255)（选中态 / 主按钮 / 焦点环）
const ACCENT_BLUE: Color = Color::from_rgba8(0, 122, 255, 255);

/// 强调绿·Mac 系统绿 rgb(52,199,89)（完成态 / 信息条专用·不用于选中态）
const ACCENT_GREEN: Color = Color::from_rgba8(52, 199, 89, 255);

/// 中性灰 rgb(199,199,204)（步骤指示器未到圆 / 连线）
const NEUTRAL_GRAY: Color = Color::from_rgba8(199, 199, 204, 255);

/// 边框灰 rgb(209,209,214)（输入框 / 未选中 badge / 次按钮描边）
const BORDER_GRAY: Color = Color::from_rgba8(209, 209, 214, 255);

/// 控件浅底 rgb(247,247,250)（输入框 / 未选中 badge 内填充）
const CONTROL_FILL: Color = Color::from_rgba8(247, 247, 250, 255);

/// 副文字 rgb(60,60,67)（输入标签 / 未选中 badge 文字）
const TEXT_SECONDARY: Color = Color::from_rgba8(60, 60, 67, 255);

/// 副文字·弱化 rgb(60,60,67) alpha 220（非焦点输入回显）
const TEXT_SECONDARY_SOFT: Color = Color::from_rgba8(60, 60, 67, 220);

/// 末级弱文字 rgb(174,174,178)（步骤指示器未到标签）
const TEXT_QUATERNARY: Color = Color::from_rgba8(174, 174, 178, 255);

/// 信息条文字·深绿 rgb(36,138,61)（绿底信息条上的说明文字）
const INFO_TEXT_GREEN: Color = Color::from_rgba8(36, 138, 61, 255);

/// 信息条底色·系统绿低透明 rgb(52,199,89) alpha 30
const INFO_BG_GREEN: Color = Color::from_rgba8(52, 199, 89, 30);

// ─── hover 态色（Mac：悬停轻微加深·不变形不跳色）───────────────────────────

/// 系统蓝 hover 加深 rgb(0,106,225)
const ACCENT_BLUE_HOVER: Color = Color::from_rgba8(0, 106, 225, 255);
/// 控件浅底 hover 加深 rgb(238,238,242)
const CONTROL_FILL_HOVER: Color = Color::from_rgba8(238, 238, 242, 255);
/// 边框灰 hover 加深 rgb(184,184,190)
const BORDER_GRAY_HOVER: Color = Color::from_rgba8(184, 184, 190, 255);
/// 白底次按钮 hover 浅灰 rgb(246,246,248)
const CARD_WHITE_HOVER: Color = Color::from_rgba8(246, 246, 248, 255);

// ─── 布局常量（比例·相对 w/h）────────────────────────────────────────────

/// 卡片横向留白比（左右各占 w 的 20%）
const CARD_MARGIN_X: f64 = 0.20;
/// 卡片纵向起始比（顶部占 h 的 5%·加高卡片装下 RegisterOnline 步：硬件锚 + 4 输入字段 + 按钮行）
const CARD_TOP: f64 = 0.05;
/// 卡片底部比（97%·同上·为离线两步激活的锚显示腾纵向空间）
const CARD_BOTTOM: f64 = 0.97;
/// 卡片圆角半径
const CARD_RADIUS: f64 = 18.0;

// ─── 公共入口 ─────────────────────────────────────────────────────────────

/// 根据 `FirstbootState` 构建 vello 首配 UI 场景（WP-1B：含真文字渲染）。
///
/// 调用方按帧调用，传入当前状态即可；场景完整重建（无增量）。
///
/// # 参数
/// - `state`：当前 firstboot 配置状态
/// - `width` / `height`：渲染目标分辨率（像素）
/// - `text`：TextRenderer 引用（每帧复用·不重建 FontSystem）
pub fn build_firstboot_scene(
    state: &FirstbootState,
    width: u32,
    height: u32,
    text: &mut TextRenderer,
) -> Scene {
    let layout = firstboot_layout(state, width, height);
    build_firstboot_scene_with_layout(state, &layout, width, height, text, None)
}

/// 使用预计算的 layout 构建 vello 场景（供 shell 复用同一 layout 做 hit-test）。
///
/// `text` 参数为 TextRenderer 可变引用，用于 shaping/渲染真文字（每帧从 shell 传入）。
pub fn build_firstboot_scene_with_layout(
    state: &FirstbootState,
    layout: &FirstbootLayout,
    width: u32,
    height: u32,
    text: &mut TextRenderer,
    hovered: Option<&HitElement>,
) -> Scene {
    let mut scene = Scene::new();
    let w = width as f64;
    let h = height as f64;
    let card = &layout.card;

    // 1. 全屏浅灰画布
    draw_background(&mut scene, w, h);

    // 2. 居中白色圆角大卡片（软阴影）
    draw_card(&mut scene, card);

    let locale = state.locale;

    // 3. 顶部标题区（真实测宽居中）
    draw_title_area(&mut scene, layout, state, text);

    // 4. 三步指示器（网络→模型→身份·Done 完成页不画·保持干净）
    if state.current_step != FirstbootStep::Done {
        draw_step_indicator(&mut scene, layout, &state.current_step, text, locale);
    }

    // 5. 当前步骤表单区（节标题 + 模式 badge + 信息条；Done 为完成画面）
    match &state.current_step {
        FirstbootStep::NetworkSetup => draw_step_network(&mut scene, layout, state, text, hovered, locale),
        FirstbootStep::LlmSetup => draw_step_llm(&mut scene, layout, &state.llm, text, hovered, locale),
        FirstbootStep::IdentityActivation => {
            draw_step_identity(&mut scene, layout, &state.identity, &state.machine_anchor, text, hovered, locale)
        }
        FirstbootStep::Done => draw_step_done(&mut scene, card, text, locale),
    }

    // 6. 输入字段（标签 + 输入框·矩形与标签 y 全部来自 layout）
    for (field_id, rect, label_top_y) in &layout.input_fields {
        draw_labeled_input(&mut scene, text, field_label(field_id, locale), (rect.x0, *label_top_y), rect);
    }

    // 7. 按钮（可见性由 layout 按步骤决定·矩形来自 layout）
    if let Some(r) = &layout.next_button {
        draw_next_button(&mut scene, r, text, matches!(hovered, Some(HitElement::NextButton)), locale);
    }
    if let Some(r) = &layout.prev_button {
        draw_prev_button(&mut scene, r, text, matches!(hovered, Some(HitElement::PrevButton)), locale);
    }
    if let Some(r) = &layout.finish_button {
        draw_finish_button(&mut scene, r, text, matches!(hovered, Some(HitElement::FinishButton)), locale);
    }
    if let Some(r) = &layout.skip_button {
        draw_skip_button(&mut scene, r, text, matches!(hovered, Some(HitElement::SkipButton)), locale);
    }

    // 8. 焦点字段高亮（系统蓝焦点环）+ 焦点字段输入回显
    if let Some(focused) = &state.focused_field {
        for (field_id, rect, _) in &layout.input_fields {
            if field_id == focused {
                // 系统蓝覆盖边框（外框 + 内缩 2px 浅底·焦点环略粗于发丝线·Mac 焦点语义）
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    ACCENT_BLUE,
                    None,
                    &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 8.0),
                );
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    CONTROL_FILL,
                    None,
                    &RoundedRect::new(rect.x0 + 2.0, rect.y0 + 2.0, rect.x1 - 2.0, rect.y1 - 2.0, 6.5),
                );

                // 输入回显：在焦点输入框内垂直居中渲染当前输入值（近黑主文字）
                let value = get_field_display_value(state, field_id);
                if !value.is_empty() {
                    text.draw_text_in_box(
                        &mut scene, &value,
                        rect.x0, rect.y0, rect.x1, rect.y1,
                        14.0, TEXT_PRIMARY, HAlign::Left(12.0),
                    );
                }
                break;
            }
        }
    }

    // 9. 非焦点字段的输入回显（已有值的字段显示当前值·副文字弱化）
    for (field_id, rect, _) in &layout.input_fields {
        if Some(field_id) == state.focused_field.as_ref() {
            continue; // 焦点字段已在步骤8渲染
        }
        let value = get_field_display_value(state, field_id);
        if !value.is_empty() {
            text.draw_text_in_box(
                &mut scene, &value,
                rect.x0, rect.y0, rect.x1, rect.y1,
                14.0, TEXT_SECONDARY_SOFT, HAlign::Left(12.0),
            );
        }
    }

    // 10. T6 键盘焦点环：在当前焦点元素（badge/按钮/输入框）外缘画 Mac 风蓝色焦点环。
    //     输入框焦点已在步骤8用蓝边框表达，此处补 badge / 按钮的焦点环（键盘导航可见）。
    if let Some(focus) = &state.focus {
        if let Some(rect) = focus_rect(focus, layout) {
            // 输入框圆角 8 / badge 8 / 按钮 10——统一用 9 包裹，视觉一致。
            draw_focus_ring(&mut scene, &rect, 9.0);
        }
    }

    scene
}

/// 把 `Focusable` 映射到 layout 里对应的命中矩形（焦点环绘制用）。
/// 找不到（如当前步骤无该元素）返回 None，调用方跳过绘制。
fn focus_rect(focus: &Focusable, layout: &FirstbootLayout) -> Option<HitRect> {
    match focus {
        Focusable::ModeBadge { field_id, index } => {
            let badges = match field_id {
                FieldId::NetworkMode => &layout.network_mode_badges,
                FieldId::LlmMode => &layout.llm_mode_badges,
                FieldId::LlmProvider => &layout.llm_provider_badges,
                FieldId::IdentityMode => &layout.identity_mode_badges,
                FieldId::TimezoneMode => &layout.timezone_mode_badges,
                _ => return None,
            };
            badges.get(*index).copied()
        }
        Focusable::InputField(fid) => layout
            .input_fields
            .iter()
            .find(|(f, _, _)| f == fid)
            .map(|(_, r, _)| *r),
        Focusable::PrevButton => layout.prev_button,
        Focusable::NextButton => layout.next_button,
        Focusable::FinishButton => layout.finish_button,
        Focusable::SkipButton => layout.skip_button,
    }
}

// ─── 卡片边界结构 ─────────────────────────────────────────────────────────

/// 卡片边界·派生各子区域坐标（字段公开·供 layout 与 draw 共用）
pub struct CardBounds {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    pub w: f64,
    pub h: f64,
    /// 水平中心
    pub cx: f64,
}

impl CardBounds {
    fn compute(screen_w: f64, screen_h: f64) -> Self {
        let x0 = screen_w * CARD_MARGIN_X;
        let y0 = screen_h * CARD_TOP;
        let x1 = screen_w * (1.0 - CARD_MARGIN_X);
        let y1 = screen_h * CARD_BOTTOM;
        let w = x1 - x0;
        let h = y1 - y0;
        let cx = x0 + w / 2.0;
        Self { x0, y0, x1, y1, w, h, cx }
    }

    /// 卡片内水平留白后的内容区 x 坐标（左/右·留白 10% 呼吸感）
    pub fn content_x0(&self) -> f64 {
        self.x0 + self.w * 0.10
    }
    pub fn content_x1(&self) -> f64 {
        self.x1 - self.w * 0.10
    }
    pub fn content_width(&self) -> f64 {
        self.content_x1() - self.content_x0()
    }
}

// ─── 场景元素绘制函数 ─────────────────────────────────────────────────────

fn draw_background(scene: &mut Scene, w: f64, h: f64) {
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        BG_CANVAS,
        None,
        &Rect::new(0.0, 0.0, w, h),
    );
}

fn draw_card(scene: &mut Scene, card: &CardBounds) {
    // Mac 真高斯软阴影（vello draw_blurred_rounded_rect·替掉旧叠层假阴影的台阶感）
    scene.draw_blurred_rounded_rect(
        Affine::IDENTITY,
        Rect::new(card.x0, card.y0 + 6.0, card.x1, card.y1 + 6.0),
        Color::from_rgba8(0, 0, 0, 60),
        CARD_RADIUS,
        14.0,
    );

    // 卡片主体·纯白圆角（无顶部色条·Mac 干净卡片）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        CARD_WHITE,
        None,
        &RoundedRect::new(card.x0, card.y0, card.x1, card.y1, CARD_RADIUS),
    );
}

/// 顶部标题区（真实测宽居中·坐标来自 layout）
fn draw_title_area(scene: &mut Scene, layout: &FirstbootLayout, state: &FirstbootState, text: &mut TextRenderer) {
    // 品牌标题「AgentX OS」（近黑主文字·居中·Semibold 标题字重·i18n）
    text.draw_text_centered_w(
        scene, t(MsgKey::FirstbootBrandTitle, state.locale),
        layout.title_center_x, layout.title_top_y, 28.0, TEXT_PRIMARY, FontWeight::Semibold,
    );

    // 副标题：当前步骤提示（弱文字·居中）
    let subtitle = step_subtitle(&state.current_step, state.locale);
    text.draw_text_centered(
        scene, subtitle,
        layout.title_center_x, layout.subtitle_top_y, 16.0, TEXT_MUTED,
    );
}

/// 三步指示器（横排·圆点 + 连线·当前步系统蓝·已完成系统绿·未到中性灰）
fn draw_step_indicator(scene: &mut Scene, layout: &FirstbootLayout, current: &FirstbootStep, text: &mut TextRenderer, locale: Locale) {
    let ind = &layout.step_indicator;
    let y = ind.center_y;
    let radius = ind.radius;
    let xs = &ind.xs;

    // 连线（一段·已完成段绿·未到段中性灰）
    for i in 0..1usize {
        let line_color = if step_index(current) > i {
            ACCENT_GREEN
        } else {
            NEUTRAL_GRAY
        };
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            line_color,
            None,
            &Rect::new(xs[i] + radius, y - 1.0, xs[i + 1] - radius, y + 1.0),
        );
    }

    // 两个配置步骤圆（网络 / 模型）——身份步已砍（AGIN 联网后自动注册·无需用户配）。
    let steps = [FirstbootStep::NetworkSetup, FirstbootStep::LlmSetup];
    for (i, step) in steps.iter().enumerate() {
        let color = if step == current {
            ACCENT_BLUE
        } else if step_index(current) > i {
            ACCENT_GREEN
        } else {
            NEUTRAL_GRAY
        };
        // 高亮步骤圆·加白色外环
        if step == current {
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                CARD_WHITE,
                None,
                &Circle::new((xs[i], y), radius + 3.0),
            );
        }
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            color,
            None,
            &Circle::new((xs[i], y), radius),
        );

        // 步骤标签（圆下方·真实测宽居中·当前蓝/已完成绿/未到弱灰）
        let lbl_color = if step == current {
            ACCENT_BLUE
        } else if step_index(current) > i {
            ACCENT_GREEN
        } else {
            TEXT_QUATERNARY
        };
        text.draw_text_centered(scene, step_label(step, locale), xs[i], ind.label_top_y, 12.0, lbl_color);
    }
}

/// 返回当前步骤的数字索引（0/1/2/3）
fn step_index(step: &FirstbootStep) -> usize {
    match step {
        FirstbootStep::NetworkSetup => 0,
        FirstbootStep::LlmSetup => 1,
        FirstbootStep::IdentityActivation => 2,
        FirstbootStep::Done => 3,
    }
}

// ─── Step 1：网络配置 ──────────────────────────────────────────────────────

fn draw_step_network(scene: &mut Scene, layout: &FirstbootLayout, state: &FirstbootState, text: &mut TextRenderer, hovered: Option<&HitElement>, locale: Locale) {
    let network = &state.network;
    // 节标题
    draw_section_title(scene, layout, step_title_text(&FirstbootStep::NetworkSetup, locale), text);

    // 网络模式选择器·三个 badge（矩形来自 layout）
    let active_idx: usize = match network {
        NetworkConfig::Dhcp => 0,
        NetworkConfig::Static { .. } => 1,
        NetworkConfig::Wifi { .. } => 2,
    };
    for (i, rect) in layout.network_mode_badges.iter().enumerate() {
        let is_hov = matches!(hovered, Some(HitElement::NetworkModeBadge(j)) if *j == i);
        draw_mode_badge(scene, rect, network_mode_label(i, locale), i == active_idx, is_hov, text);
    }

    // DHCP 模式无输入字段 → 信息条（输入字段由场景构建步骤6统一绘制）
    // TODO(i18n 增量): 信息条文案暂留中文写死，后续按 key 迁入 i18n 表
    if let Some(bar) = &layout.info_bar {
        draw_info_bar(scene, bar, "自动获取 IP（DHCP）·无需手动配置", text);
    }

    // Wi-Fi 模式：扫描列表标题条 + 可选 SSID 行（无线配网核心交互·C-2）
    if matches!(network, NetworkConfig::Wifi { .. }) {
        draw_wifi_scan_list(scene, layout, state, text, hovered, locale);
    }

    // ── 时区节小标题 + 候选 badge 网格（网络内容下方）──
    if let Some((tx, ty)) = layout.timezone_label_pos {
        text.draw_text_w(scene, t(MsgKey::FirstbootTimezoneLabel, locale), tx, ty, 14.0, TEXT_PRIMARY, FontWeight::Semibold);
    }
    let tz_active_idx = state.timezone.selected_index();
    for (i, rect) in layout.timezone_mode_badges.iter().enumerate() {
        let is_hov = matches!(hovered, Some(HitElement::TimezoneModeBadge(j)) if *j == i);
        draw_mode_badge(scene, rect, timezone_label(i), i == tz_active_idx, is_hov, text);
    }
}

/// Wi-Fi 扫描列表（标题条 + 可点选 SSID 行·选中行高亮）。
fn draw_wifi_scan_list(scene: &mut Scene, layout: &FirstbootLayout, state: &FirstbootState, text: &mut TextRenderer, hovered: Option<&HitElement>, locale: Locale) {
    let selected_ssid = match &state.network {
        NetworkConfig::Wifi { ssid, .. } => ssid.as_str(),
        _ => "",
    };

    if let Some(hdr) = &layout.wifi_scan_header {
        let title = if state.wifi_scanning {
            t(MsgKey::WifiScanning, locale)
        } else if state.wifi_scan.is_empty() {
            t(MsgKey::WifiScanEmpty, locale)
        } else {
            t(MsgKey::WifiScanListTitle, locale)
        };
        text.draw_text(scene, title, hdr.x0, hdr.y0, 12.0, TEXT_SECONDARY);
    }

    for (i, rect) in layout.wifi_scan_rows.iter().enumerate() {
        let Some(net) = state.wifi_scan.get(i) else { continue };
        let is_selected = !selected_ssid.is_empty() && net.ssid == selected_ssid;
        let is_hov = matches!(hovered, Some(HitElement::WifiScanRow(j)) if *j == i);
        draw_wifi_row(scene, rect, net, is_selected, is_hov, text, locale);
    }
}

/// 单条 Wi-Fi 扫描行：左 SSID·右 信号%/锁标识·选中蓝边·hover 浅底。
fn draw_wifi_row(scene: &mut Scene, rect: &HitRect, net: &WifiNetwork, selected: bool, hovered: bool, text: &mut TextRenderer, locale: Locale) {
    let fill = if selected {
        Color::from_rgba8(0, 122, 255, 28)
    } else if hovered {
        CONTROL_FILL_HOVER
    } else {
        CONTROL_FILL
    };
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        fill,
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 8.0),
    );
    let border = if selected { ACCENT_BLUE } else { BORDER_GRAY };
    style::draw_hairline_border(scene, &Rect::new(rect.x0, rect.y0, rect.x1, rect.y1), 8.0, border);

    let name_color = if selected { ACCENT_BLUE } else { TEXT_PRIMARY };
    let weight = if selected { FontWeight::Semibold } else { FontWeight::Regular };
    text.draw_text_in_box_w(scene, &net.ssid, rect.x0, rect.y0, rect.x1, rect.y1, 14.0, name_color, HAlign::Left(14.0), weight);

    let lock = if net.secured { "🔒" } else { t(MsgKey::WifiOpenNetwork, locale) };
    let meta = format!("{}  {}%", lock, net.signal);
    text.draw_text_in_box(scene, &meta, rect.x0, rect.y0, rect.x1, rect.y1, 11.0, TEXT_MUTED, HAlign::Right(14.0));
}

/// 时区候选 badge 标签：取 IANA id 末段城市名。
fn timezone_label(index: usize) -> &'static str {
    match COMMON_TIMEZONES.get(index).copied() {
        Some("Asia/Shanghai") => "上海",
        Some("Asia/Hong_Kong") => "香港",
        Some("Asia/Tokyo") => "东京",
        Some("Asia/Singapore") => "新加坡",
        Some("UTC") => "UTC",
        Some("Europe/London") => "伦敦",
        Some("America/New_York") => "纽约",
        Some("America/Los_Angeles") => "洛杉矶",
        _ => "?",
    }
}

// ─── Step 2：LLM 配置 ──────────────────────────────────────────────────────

fn draw_step_llm(scene: &mut Scene, layout: &FirstbootLayout, llm: &LlmConfig, text: &mut TextRenderer, hovered: Option<&HitElement>, locale: Locale) {
    // 节标题
    draw_section_title(scene, layout, step_title_text(&FirstbootStep::LlmSetup, locale), text);

    // 模式选择器·三个 badge（矩形来自 layout）
    let active_idx: usize = match llm {
        LlmConfig::RemoteApi { .. } => 0,
        LlmConfig::LocalModel { .. } => 1,
        LlmConfig::SkipForNow => 2,
    };
    for (i, rect) in layout.llm_mode_badges.iter().enumerate() {
        let is_hov = matches!(hovered, Some(HitElement::LlmModeBadge(j)) if *j == i);
        draw_mode_badge(scene, rect, llm_mode_label(i, locale), i == active_idx, is_hov, text);
    }

    // 远端 API 模式：厂商预设 badge 网格（用户先选厂商·base_url 自动填入）
    if let LlmConfig::RemoteApi { provider_index, .. } = llm {
        for (i, rect) in layout.llm_provider_badges.iter().enumerate() {
            let is_hov = matches!(hovered, Some(HitElement::LlmProviderBadge(j)) if *j == i);
            let label = LLM_PROVIDER_PRESETS.get(i).map(|p| p.name).unwrap_or("?");
            draw_mode_badge(scene, rect, label, i == *provider_index, is_hov, text);
        }
    }

    // 暂跳过模式无输入字段 → 信息条
    // TODO(i18n 增量): 信息条文案暂留中文写死，后续按 key 迁入 i18n 表
    if let Some(bar) = &layout.info_bar {
        draw_info_bar(scene, bar, "暂跳过·LLM 功能进入降级离线模式", text);
    }
}

// ─── Step 3：身份激活 ──────────────────────────────────────────────────────

fn draw_step_identity(scene: &mut Scene, layout: &FirstbootLayout, state_identity: &IdentityConfig, machine_anchor: &str, text: &mut TextRenderer, hovered: Option<&HitElement>, locale: Locale) {
    use super::firstboot::FirstbootStep as FbStep;
    // 节标题
    draw_section_title(scene, layout, step_title_text(&FbStep::IdentityActivation, locale), text);

    // 模式选择器·两个 badge（矩形来自 layout）
    let active_idx: usize = match state_identity {
        IdentityConfig::RegisterOnline { .. } => 0,
        IdentityConfig::OfflineMode => 1,
    };
    for (i, rect) in layout.identity_mode_badges.iter().enumerate() {
        let is_hov = matches!(hovered, Some(HitElement::IdentityModeBadge(j)) if *j == i);
        draw_mode_badge(scene, rect, identity_mode_label(i, locale), i == active_idx, is_hov, text);
    }

    // RegisterOnline 模式：在输入字段上方显示只读本机硬件锚（离线两步激活用）
    if matches!(state_identity, IdentityConfig::RegisterOnline { .. }) {
        // 锚显示区：badge 行下方 fields_top 处（与 layout 中 anchor_zone_h=46 对齐）
        // 锚标签 y = badge_y + badge_h + 16（同 fields_top）
        // 锚值 y = 标签 y + 13 + 4
        if !layout.identity_mode_badges.is_empty() {
            let badge_bottom = layout.identity_mode_badges[0].y1;
            let anchor_label_y = badge_bottom + 16.0;
            let anchor_value_y = anchor_label_y + 17.0; // 标签 13px + gap 4px
            let x0 = layout.card.content_x0();
            let x1 = layout.card.content_x1();

            // 标签（副文字·同 draw_labeled_input 风格）
            // 明确标注：锚仅办公套件激活需要；在线注册用户无需关注
            let label = "本机硬件锚（仅办公套件激活需要·复制到网站换许可证）";
            text.draw_text(scene, label, x0, anchor_label_y, 12.0, TEXT_SECONDARY);

            // 锚值（只读·近黑主文字·偏小字号 11px 因串长 64 字符·截断折叠逻辑靠 draw_text_in_box）
            let anchor_display = if machine_anchor.is_empty() {
                "（计算中…）"
            } else {
                machine_anchor
            };
            // 绘制只读文本：使用浅底背景框（控件填充色）模拟只读输入框视觉，无焦点环、无命中测试
            let bar_y0 = anchor_value_y;
            let bar_y1 = bar_y0 + 24.0;
            scene.fill(
                vello::peniko::Fill::NonZero,
                vello::kurbo::Affine::IDENTITY,
                CONTROL_FILL,
                None,
                &vello::kurbo::RoundedRect::new(x0, bar_y0, x1, bar_y1, 6.0),
            );
            super::style::draw_hairline_border(
                scene,
                &vello::kurbo::Rect::new(x0, bar_y0, x1, bar_y1),
                6.0,
                BORDER_GRAY,
            );
            text.draw_text_in_box(
                scene, anchor_display,
                x0, bar_y0, x1, bar_y1,
                11.0, TEXT_SECONDARY_SOFT, super::text::HAlign::Left(8.0),
            );
        }
    }

    // 离线模式无输入字段 → 信息条
    // TODO(i18n 增量): 信息条文案暂留中文写死，后续按 key 迁入 i18n 表
    if let Some(bar) = &layout.info_bar {
        draw_info_bar(scene, bar, "离线模式·AGIN 身份功能不可用·可后续激活", text);
    }
}

// ─── Step Done ─────────────────────────────────────────────────────────────

fn draw_step_done(scene: &mut Scene, card: &CardBounds, text: &mut TextRenderer, locale: Locale) {
    let cx = card.cx;
    // done 画面无交互·布局就地基于 card 推导，不进 FirstbootLayout
    // 完成页不画指示器 → 勾圆取卡片纵向 42% 处·视觉重心略偏上
    let check_cy = card.y0 + card.h * 0.42;
    let check_r = 40.0;

    // 大勾选圆（系统绿·完成态专属色）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ACCENT_GREEN,
        None,
        &Circle::new((cx, check_cy), check_r),
    );

    // 完成勾「✓」在勾圆外接方框内真居中
    text.draw_text_in_box(
        scene, "✓",
        cx - check_r, check_cy - check_r, cx + check_r, check_cy + check_r,
        36.0, TEXT_WHITE, HAlign::Center,
    );

    // 完成文案（真实测宽居中·近黑主文字）
    text.draw_text_centered_w(scene, t(MsgKey::FirstbootDoneMessage, locale), cx, check_cy + check_r + 28.0, 20.0, TEXT_PRIMARY, FontWeight::Semibold);
}

// ─── 通用小组件 ───────────────────────────────────────────────────────────

/// 节标题（「网络配置」等·近黑主文字·位置来自 layout）
fn draw_section_title(scene: &mut Scene, layout: &FirstbootLayout, title: &str, text: &mut TextRenderer) {
    let (x, top_y) = layout.section_title_pos;
    text.draw_text_w(scene, title, x, top_y, 18.0, TEXT_PRIMARY, FontWeight::Semibold);
}

/// 模式 badge（选中 = 系统蓝填充白字·未选中 = 控件浅底 + 灰描边 + 副文字·hover 轻微加深）
fn draw_mode_badge(scene: &mut Scene, rect: &HitRect, label: &str, selected: bool, hovered: bool, text: &mut TextRenderer) {
    if selected {
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            if hovered { ACCENT_BLUE_HOVER } else { ACCENT_BLUE },
            None,
            &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 8.0),
        );
    } else {
        // 描边模拟：外框灰 + 内缩 1px 浅底填充·发丝线（hover 双双加深）
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            if hovered { BORDER_GRAY_HOVER } else { BORDER_GRAY },
            None,
            &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 8.0),
        );
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            if hovered { CONTROL_FILL_HOVER } else { CONTROL_FILL },
            None,
            &RoundedRect::new(rect.x0 + 1.0, rect.y0 + 1.0, rect.x1 - 1.0, rect.y1 - 1.0, 7.0),
        );
    }

    // badge 标签（真实测宽·盒内居中·选中态用 Semibold 强调）
    let lbl_color = if selected { TEXT_WHITE } else { TEXT_SECONDARY };
    let lbl_weight = if selected { FontWeight::Semibold } else { FontWeight::Regular };
    text.draw_text_in_box_w(scene, label, rect.x0, rect.y0, rect.x1, rect.y1, 13.0, lbl_color, HAlign::Center, lbl_weight);
}

/// 带标签的输入框（标签位置与输入框矩形均来自 layout·本函数不再自算偏移）
fn draw_labeled_input(
    scene: &mut Scene,
    text: &mut TextRenderer,
    label: &str,
    label_pos: (f64, f64),
    input_rect: &HitRect,
) {
    // 标签（副文字·输入框上方）
    text.draw_text(scene, label, label_pos.0, label_pos.1, 12.0, TEXT_SECONDARY);

    // 输入框：浅底填充 + 真 1px 发丝线描边（替掉「外框填充 + 内缩」伪边框·细而齐）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        CONTROL_FILL,
        None,
        &RoundedRect::new(input_rect.x0, input_rect.y0, input_rect.x1, input_rect.y1, 8.0),
    );
    style::draw_hairline_border(
        scene,
        &Rect::new(input_rect.x0, input_rect.y0, input_rect.x1, input_rect.y1),
        8.0,
        BORDER_GRAY,
    );
    // 输入回显由 build_firstboot_scene_with_layout 步骤8/9负责（焦点/非焦点分开），避免重复绘制
}

/// 信息提示条（无需输入的模式·如 DHCP / 暂跳过 / 离线·绿系信息条）
fn draw_info_bar(scene: &mut Scene, rect: &HitRect, message: &str, text: &mut TextRenderer) {
    // 浅绿底条
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        INFO_BG_GREEN,
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 8.0),
    );
    // 左侧系统绿竖线
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ACCENT_GREEN,
        None,
        &Rect::new(rect.x0, rect.y0 + 8.0, rect.x0 + 4.0, rect.y1 - 8.0),
    );
    // 提示文字（盒内垂直居中·左留 14px 避开 4px 竖线）
    text.draw_text_in_box(scene, message, rect.x0, rect.y0, rect.x1, rect.y1, 13.0, INFO_TEXT_GREEN, HAlign::Left(14.0));
}

/// 「下一步」主按钮（系统蓝填充·白字·矩形来自 layout·hover 加深）
fn draw_next_button(scene: &mut Scene, rect: &HitRect, text: &mut TextRenderer, hovered: bool, locale: Locale) {
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        if hovered { ACCENT_BLUE_HOVER } else { ACCENT_BLUE },
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 10.0),
    );
    text.draw_text_in_box_w(scene, t(MsgKey::FirstbootBtnNext, locale), rect.x0, rect.y0, rect.x1, rect.y1, 15.0, TEXT_WHITE, HAlign::Center, FontWeight::Semibold);
}

/// 「上一步」次要按钮（Mac 次按钮·白底 + 灰描边 + 近黑文字·矩形来自 layout·hover 浅灰底）
fn draw_prev_button(scene: &mut Scene, rect: &HitRect, text: &mut TextRenderer, hovered: bool, locale: Locale) {
    // Mac 次按钮：白底填充 + 真 1px 发丝线描边（替掉「外框填充 + 内缩白底」伪边框）
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        if hovered { CARD_WHITE_HOVER } else { CARD_WHITE },
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 10.0),
    );
    style::draw_hairline_border(
        scene,
        &Rect::new(rect.x0, rect.y0, rect.x1, rect.y1),
        10.0,
        BORDER_GRAY,
    );
    text.draw_text_in_box_w(scene, t(MsgKey::FirstbootBtnPrev, locale), rect.x0, rect.y0, rect.x1, rect.y1, 14.0, TEXT_PRIMARY, HAlign::Center, FontWeight::Semibold);
}

/// 「完成配置」主按钮（Step 3·系统蓝主操作·白字·矩形来自 layout·hover 加深）
fn draw_finish_button(scene: &mut Scene, rect: &HitRect, text: &mut TextRenderer, hovered: bool, locale: Locale) {
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        if hovered { ACCENT_BLUE_HOVER } else { ACCENT_BLUE },
        None,
        &RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, 10.0),
    );
    text.draw_text_in_box_w(scene, t(MsgKey::FirstbootBtnFinish, locale), rect.x0, rect.y0, rect.x1, rect.y1, 15.0, TEXT_WHITE, HAlign::Center, FontWeight::Semibold);
}

/// 「跳过」幽灵按钮（Step 3·纯文字·弱灰·矩形来自 layout·hover 文字加深）
fn draw_skip_button(scene: &mut Scene, rect: &HitRect, text: &mut TextRenderer, hovered: bool, locale: Locale) {
    let color = if hovered { TEXT_SECONDARY } else { TEXT_MUTED };
    text.draw_text_in_box(scene, t(MsgKey::FirstbootBtnSkip, locale), rect.x0, rect.y0, rect.x1, rect.y1, 12.0, color, HAlign::Center);
}

// ─── WP-1B 文案常量函数（i18n 入口·统一集中·便于将来加语言）─────────────

/// 步骤副标题（卡片顶部，品牌标题下方·i18n）
fn step_subtitle(step: &FirstbootStep, locale: Locale) -> &'static str {
    let key = match step {
        FirstbootStep::NetworkSetup => MsgKey::FirstbootSubtitleNetwork,
        FirstbootStep::LlmSetup => MsgKey::FirstbootSubtitleLlm,
        FirstbootStep::IdentityActivation => MsgKey::FirstbootSubtitleIdentity,
        FirstbootStep::Done => MsgKey::FirstbootSubtitleDone,
    };
    t(key, locale)
}

/// 步骤区域大标题（表单区上方·i18n）
fn step_title_text(step: &FirstbootStep, locale: Locale) -> &'static str {
    let key = match step {
        FirstbootStep::NetworkSetup => MsgKey::FirstbootSectionNetwork,
        FirstbootStep::LlmSetup => MsgKey::FirstbootSectionLlm,
        FirstbootStep::IdentityActivation => MsgKey::FirstbootSectionIdentity,
        FirstbootStep::Done => MsgKey::FirstbootSectionDone,
    };
    t(key, locale)
}

/// 步骤指示器标签（圆点下方小字·i18n）
fn step_label(step: &FirstbootStep, locale: Locale) -> &'static str {
    let key = match step {
        FirstbootStep::NetworkSetup => MsgKey::FirstbootStepLabelNetwork,
        FirstbootStep::LlmSetup => MsgKey::FirstbootStepLabelLlm,
        FirstbootStep::IdentityActivation => MsgKey::FirstbootStepLabelIdentity,
        FirstbootStep::Done => MsgKey::FirstbootStepLabelDone,
    };
    t(key, locale)
}

/// 网络模式 badge 标签（index 0=DHCP 1=静态IP 2=Wi-Fi·i18n）
fn network_mode_label(index: usize, locale: Locale) -> &'static str {
    match index {
        0 => t(MsgKey::NetModeDhcp, locale),
        1 => t(MsgKey::NetModeStatic, locale),
        2 => t(MsgKey::NetModeWifi, locale),
        _ => "?",
    }
}

/// LLM 模式 badge 标签（index 0=远端API 1=本地模型 2=暂跳过·i18n）
fn llm_mode_label(index: usize, locale: Locale) -> &'static str {
    match index {
        0 => t(MsgKey::LlmModeRemote, locale),
        1 => t(MsgKey::LlmModeLocal, locale),
        2 => t(MsgKey::LlmModeSkip, locale),
        _ => "?",
    }
}

/// 身份模式 badge 标签（index 0=在线注册 1=离线模式·i18n）
fn identity_mode_label(index: usize, locale: Locale) -> &'static str {
    match index {
        0 => t(MsgKey::IdentityModeOnline, locale),
        1 => t(MsgKey::IdentityModeOffline, locale),
        _ => "?",
    }
}

/// 字段标签文案（对应 FieldId·i18n）
pub fn field_label(field: &FieldId, locale: Locale) -> &'static str {
    let key = match field {
        FieldId::NetworkMode => MsgKey::FieldNetworkMode,
        FieldId::StaticIp => MsgKey::FieldStaticIp,
        FieldId::StaticPrefixLen => MsgKey::FieldStaticPrefixLen,
        FieldId::StaticGateway => MsgKey::FieldStaticGateway,
        FieldId::StaticDns => MsgKey::FieldStaticDns,
        FieldId::WifiSsid => MsgKey::FieldWifiSsid,
        FieldId::WifiPassword => MsgKey::FieldWifiPassword,
        FieldId::LlmMode => MsgKey::FieldLlmMode,
        // LlmProvider 是 badge 选择行，不作为输入字段标签渲染；此处返回空串
        FieldId::LlmProvider => return "API 厂商",
        FieldId::LlmBaseUrl => MsgKey::FieldLlmBaseUrl,
        FieldId::LlmApiKey => MsgKey::FieldLlmApiKey,
        FieldId::LlmModelId => MsgKey::FieldLlmModelId,
        FieldId::LlmLocalPath => MsgKey::FieldLlmLocalPath,
        FieldId::IdentityMode => MsgKey::FieldIdentityMode,
        FieldId::AginEndpoint => MsgKey::FieldAginEndpoint,
        FieldId::OperatorCredential => MsgKey::FieldOperatorCredential,
        FieldId::TimezoneMode => MsgKey::FieldTimezoneMode,
        FieldId::OfficeOrgId => MsgKey::FieldOfficeOrgId,
        FieldId::OfficeLicenseToken => MsgKey::FieldOfficeLicenseToken,
    };
    t(key, locale)
}

// ─── WP-1B 输入回显辅助（从 FirstbootState 取当前字段值字符串）──────────────

/// 读取指定字段当前值（用于输入框回显）
fn get_field_display_value(state: &FirstbootState, field_id: &FieldId) -> String {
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
            NetworkConfig::Wifi { password, .. } => {
                // 密码显示为星号
                "*".repeat(password.len())
            }
            _ => String::new(),
        },
        FieldId::LlmBaseUrl => match &state.llm {
            LlmConfig::RemoteApi { base_url, .. } => base_url.clone(),
            _ => String::new(),
        },
        FieldId::LlmApiKey => match &state.llm {
            LlmConfig::RemoteApi { api_key, .. } => {
                // API key 脱敏为星号·一字符一星（长度必须真实·否则光标/选区与显示错位）
                "*".repeat(api_key.chars().count())
            }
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
                // operator 凭据脱敏·一字符一星（长度真实·防光标错位）
                "*".repeat(operator_credential.chars().count())
            }
            _ => String::new(),
        },
        FieldId::OfficeOrgId => match &state.identity {
            IdentityConfig::RegisterOnline { organization_id, .. } => organization_id.clone(),
            _ => String::new(),
        },
        FieldId::OfficeLicenseToken => match &state.identity {
            IdentityConfig::RegisterOnline { office_license_token, .. } => {
                // 许可证 token 脱敏·一字符一星（长度真实·防光标错位）
                "*".repeat(office_license_token.chars().count())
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

// ─── IME 候选框渲染钩子（拼音输入法候选词·主 agent shell 调用）─────────────────

/// 在给定坐标绘制输入法候选框（拼音候选词列表·主 shell 在文本输入时调用）。
///
/// 候选框布局：
///   顶行 = 在途拼音串（composing_pinyin·斜体弱色·高亮提示输入中）
///   下方横排 = 候选词列表（序号 1-9 + 词·`selected` 项系统蓝高亮）
///
/// # 参数
/// - `scene`：当前帧 vello 场景（候选框叠加到已有内容之上）
/// - `text`：TextRenderer 引用（shaping/渲染真文字·不重建 FontSystem）
/// - `x` / `y`：候选框左上角坐标（由 shell 根据当前输入字段光标位置决定）
/// - `composing_pinyin`：当前在途拼音串（如 "zhongguo"·为空时不显示拼音行）
/// - `candidates`：候选词列表（不超过 9 项·超出截断·为空时不显示候选框）
/// - `selected`：当前高亮候选词下标（0-based·超界时无高亮）
///
/// # 与 firstboot 渲染的关系
/// 候选框不参与 FirstbootLayout / 焦点链 / 命中测试——它是浮动层，
/// 由 shell 在 build_firstboot_scene_with_layout 之后、提交场景之前叠加绘制。
pub fn draw_ime_candidates(
    scene: &mut Scene,
    text: &mut TextRenderer,
    x: f64,
    y: f64,
    composing_pinyin: &str,
    candidates: &[String],
    selected: usize,
) {
    // 候选词为空时不显示（输入法未激活 / 无候选）
    if candidates.is_empty() && composing_pinyin.is_empty() {
        return;
    }

    // ── 候选框尺寸（按真实字宽逐项测量·绝不固定死宽导致挤一团）──
    let word_size = 17.0f32; // 候选词字号
    let num_size = 12.0f32; // 序号字号
    let num_gap = 5.0; // 序号与词间距
    let item_gap = 16.0; // 候选项之间的间距
    let candidate_item_h = 34.0;
    let pinyin_row_h = if composing_pinyin.is_empty() { 0.0 } else { 24.0 };
    let v_pad = 9.0;
    let h_pad = 14.0;

    let shown: Vec<&String> = candidates.iter().take(9).collect();
    // 逐项真实宽度 = 序号宽 + 间距 + 词宽（CJK 字宽各异·必须实测）。
    let item_widths: Vec<f64> = shown
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let num_w = text.measure(&format!("{}", i + 1), num_size).width;
            let word_w = text.measure(w.as_str(), word_size).width;
            num_w + num_gap + word_w
        })
        .collect();
    // 在途拼音行宽（候选可能比拼音窄·取两者最大保证不裁切）。
    let pinyin_w = if composing_pinyin.is_empty() {
        0.0
    } else {
        text.measure(composing_pinyin, 14.0).width
    };
    let items_total: f64 =
        item_widths.iter().sum::<f64>() + item_gap * (shown.len().max(1) as f64 - 1.0);
    let content_w = items_total.max(pinyin_w);
    let box_w = (h_pad * 2.0 + content_w).max(120.0);
    let box_h = v_pad * 2.0 + pinyin_row_h + if shown.is_empty() { 0.0 } else { candidate_item_h };

    // ── 候选框背景（白底·软阴影·圆角）──
    // 软阴影
    scene.draw_blurred_rounded_rect(
        Affine::IDENTITY,
        Rect::new(x, y + 4.0, x + box_w, y + box_h + 4.0),
        Color::from_rgba8(0, 0, 0, 50),
        8.0,
        10.0,
    );
    // 白底框
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        CARD_WHITE,
        None,
        &RoundedRect::new(x, y, x + box_w, y + box_h, 8.0),
    );
    // 边框（细描边）
    scene.stroke(
        &Stroke::new(1.0),
        Affine::IDENTITY,
        BORDER_GRAY,
        None,
        &RoundedRect::new(x, y, x + box_w, y + box_h, 8.0),
    );

    let mut cursor_y = y + v_pad;

    // ── 在途拼音行（弱色·拼音串非空才画）──
    if !composing_pinyin.is_empty() {
        text.draw_text(
            scene,
            composing_pinyin,
            x + h_pad,
            cursor_y + 2.0,
            14.0,
            TEXT_SECONDARY,
        );
        cursor_y += pinyin_row_h;
    }

    // ── 候选词横排（序号 + 词·按真实宽度逐项推进·selected 项系统蓝高亮 pill）──
    if !shown.is_empty() {
        let mut ix = x + h_pad;
        for (i, word) in shown.iter().enumerate() {
            let iw = item_widths[i];
            let iy = cursor_y;
            let is_sel = i == selected;

            // 高亮背景（选中项系统蓝圆角·覆盖整项含序号·两侧各留 5px 呼吸）
            if is_sel {
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    ACCENT_BLUE,
                    None,
                    &RoundedRect::new(
                        ix - 6.0,
                        iy,
                        ix + iw + 6.0,
                        iy + candidate_item_h - 4.0,
                        7.0,
                    ),
                );
            }

            // 序号（1-based·小字弱色 / 选中白）
            let num_str = format!("{}", i + 1);
            let num_w = text.measure(&num_str, num_size).width;
            let num_color = if is_sel { TEXT_WHITE } else { TEXT_MUTED };
            text.draw_text(scene, &num_str, ix, iy + 8.0, num_size, num_color);

            // 候选词（序号右方一个间距·主文字 / 选中白）
            let word_color = if is_sel { TEXT_WHITE } else { TEXT_PRIMARY };
            text.draw_text(
                scene,
                word.as_str(),
                ix + num_w + num_gap,
                iy + 6.0,
                word_size,
                word_color,
            );

            ix += iw + item_gap;
        }
    }
}
