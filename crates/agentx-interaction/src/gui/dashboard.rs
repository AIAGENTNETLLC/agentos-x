//! 系统健康一屏数据模型（跨平台·零图形依赖）
//!
//! T8：AgentOS X 内置「系统健康」一屏面板（默认形态 = OS 内置一屏）。
//! 学 conversation.rs 纪律：本文件只含纯数据模型 + 纯文本解析函数（无 cfg 门、
//! 无文件 IO、无图形依赖），vello 渲染在 dashboard_ui.rs（Linux-only），
//! 真实 /proc / statvfs / EvidenceStore 采集探针在 product-agentx 侧
//! （dashboard_probe.rs），经 cli 桥把采集结果灌进本数据模型（与 ReplyHook 同范式）。
//!
//! 本文件只含 GUI 侧需要的：数据模型 + 展示格式化（format_bytes/format_uptime·渲染层用）。
//! 真实 /proc / statvfs 文本读取与解析在 product-agentx `dashboard_probe`（不反向依赖本
//! 图形 crate·保持 product-agentx → 不依赖 agentx-interaction 的依赖方向），cli 桥把探针
//! 结果映射成本数据模型。

// ─── 系统资源 ─────────────────────────────────────────────────────────────

/// 系统资源快照（CPU / 内存 / 磁盘 / 运行时长）。
///
/// 字段全为「已计算好的展示值」——采集探针负责从 /proc 两次采样算 CPU 占用率、
/// 从 statvfs 算磁盘使用，本结构只承载结果，渲染层零计算直接画。
#[derive(Debug, Clone, PartialEq)]
pub struct SystemVitals {
    /// CPU 总占用率百分比（0.0..=100.0）。None = 采集不到（非 Linux / 读 /proc 失败）。
    pub cpu_percent: Option<f32>,
    /// 已用内存字节数。None = 采集不到。
    pub mem_used_bytes: Option<u64>,
    /// 内存总字节数。None = 采集不到。
    pub mem_total_bytes: Option<u64>,
    /// 已用磁盘字节数（根挂载点 `/`）。None = 采集不到。
    pub disk_used_bytes: Option<u64>,
    /// 磁盘总字节数。None = 采集不到。
    pub disk_total_bytes: Option<u64>,
    /// 系统运行时长（秒）。None = 采集不到。
    pub uptime_secs: Option<u64>,
}

impl SystemVitals {
    /// 全 None 的占位（非 Linux / 采集前初始态·渲染层展示「未知」）。
    pub fn unknown() -> Self {
        Self {
            cpu_percent: None,
            mem_used_bytes: None,
            mem_total_bytes: None,
            disk_used_bytes: None,
            disk_total_bytes: None,
            uptime_secs: None,
        }
    }

    /// 内存使用率百分比（0..=100）；总量缺失或为 0 时 None。
    pub fn mem_percent(&self) -> Option<f32> {
        match (self.mem_used_bytes, self.mem_total_bytes) {
            (Some(used), Some(total)) if total > 0 => {
                Some((used as f64 / total as f64 * 100.0) as f32)
            }
            _ => None,
        }
    }

    /// 磁盘使用率百分比（0..=100）；总量缺失或为 0 时 None。
    pub fn disk_percent(&self) -> Option<f32> {
        match (self.disk_used_bytes, self.disk_total_bytes) {
            (Some(used), Some(total)) if total > 0 => {
                Some((used as f64 / total as f64 * 100.0) as f32)
            }
            _ => None,
        }
    }
}

// ─── Agent 状态 ───────────────────────────────────────────────────────────

/// Agent 运行状态（守护进程 / 身份 / 最近推理）。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentStatus {
    /// 守护进程（agent runtime）是否在运行。
    pub daemon_running: bool,
    /// agent 身份标识（AGIN / principal_id）。None = 未激活 / 采集不到。
    pub identity: Option<String>,
    /// 最近一次推理 / 动作的摘要文本。None = 暂无。
    pub last_reasoning: Option<String>,
}

impl AgentStatus {
    /// 未知占位（采集前 / 非 Linux）。
    pub fn unknown() -> Self {
        Self {
            daemon_running: false,
            identity: None,
            last_reasoning: None,
        }
    }
}

// ─── 最近动作 ─────────────────────────────────────────────────────────────

/// 最近动作列表项（来自 EvidenceStore 最近 N 条 evidence 的展示投影）。
#[derive(Debug, Clone, PartialEq)]
pub struct RecentAction {
    /// 动作类型短标签（如 "self_check_passed" / "runtime_status"）。
    pub kind: String,
    /// 一句话描述。
    pub description: String,
    /// 时间标签（如 "14:32" 或 "2026-06-14 14:32"·空串 = 不显示）。
    pub time_label: String,
}

// ─── 聚合状态 ─────────────────────────────────────────────────────────────

/// 系统健康一屏完整状态（资源 + agent + 最近动作 + 语言）。
#[derive(Debug, Clone, PartialEq)]
pub struct DashboardState {
    pub vitals: SystemVitals,
    pub agent: AgentStatus,
    /// 最近动作（按时间倒序·最新在前·渲染层取前若干条）。
    pub recent_actions: Vec<RecentAction>,
    /// 界面语言（从 conversation/firstboot 沿袭·渲染层文案走 i18n::t）。
    pub locale: super::i18n::Locale,
    /// T6 键盘全导航：当前焦点元素（dashboard 仅【返回对话】一个可交互元素）。
    pub focus: Option<DashboardFocus>,
}

// ─── T6 键盘焦点元素 ──────────────────────────────────────────────────────────

/// 系统健康一屏可获焦的交互元素（当前仅返回按钮）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashboardFocus {
    /// 【← 返回对话】按钮。
    BackButton,
}

impl DashboardState {
    /// 焦点链（仅返回按钮）。
    pub fn focus_order(&self) -> Vec<DashboardFocus> {
        vec![DashboardFocus::BackButton]
    }

    /// Tab/Shift+Tab 切焦点（单元素：在 None ↔ BackButton 间切换·末尾循环）。
    pub fn move_focus(&mut self, _forward: bool) {
        // 仅一个可焦元素：未聚焦 → 聚焦它；已聚焦 → 循环停在它（单元素环）。
        self.focus = Some(DashboardFocus::BackButton);
    }
}

impl DashboardState {
    /// 全未知占位（采集前 / 非 Linux·渲染层稳定展示「未知」「暂无记录」，绝不空屏）。
    pub fn unknown() -> Self {
        Self {
            vitals: SystemVitals::unknown(),
            agent: AgentStatus::unknown(),
            recent_actions: Vec::new(),
            locale: super::i18n::Locale::default(),
            focus: None,
        }
    }
}

// ─── 展示格式化（纯函数·跨平台可测）──────────────────────────────────────

/// 把字节数格式化为人类可读串（KB/MB/GB/TB·1024 进制·1 位小数）。
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

/// 把运行秒数格式化为「Nd Nh Nm」（天/时/分·省略为 0 的高位单位，最少显示分钟）。
pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

// ─── 测试（纯逻辑·跨平台·不依赖 GPU/文件）────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_state_is_all_none() {
        let s = DashboardState::unknown();
        assert!(s.vitals.cpu_percent.is_none());
        assert!(s.vitals.mem_percent().is_none());
        assert!(s.vitals.disk_percent().is_none());
        assert!(!s.agent.daemon_running);
        assert!(s.recent_actions.is_empty());
    }

    #[test]
    fn mem_and_disk_percent_compute() {
        let mut v = SystemVitals::unknown();
        v.mem_used_bytes = Some(2 * 1024 * 1024 * 1024);
        v.mem_total_bytes = Some(8 * 1024 * 1024 * 1024);
        assert_eq!(v.mem_percent(), Some(25.0));
        v.disk_used_bytes = Some(30);
        v.disk_total_bytes = Some(100);
        assert_eq!(v.disk_percent(), Some(30.0));
        // 总量 0 → None（防除零）
        v.mem_total_bytes = Some(0);
        assert!(v.mem_percent().is_none());
    }

    #[test]
    fn format_bytes_scales_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(8 * 1024 * 1024 * 1024), "8.0 GB");
    }

    /// T6：dashboard 焦点链仅返回按钮·Tab 聚焦它（单元素环）。
    #[test]
    fn focus_targets_back_button() {
        let mut s = DashboardState::unknown();
        assert_eq!(s.focus_order(), vec![DashboardFocus::BackButton]);
        assert!(s.focus.is_none());
        s.move_focus(true);
        assert_eq!(s.focus, Some(DashboardFocus::BackButton));
        // 单元素环：再 Tab 仍停在它
        s.move_focus(true);
        assert_eq!(s.focus, Some(DashboardFocus::BackButton));
    }

    #[test]
    fn format_uptime_drops_zero_high_units() {
        assert_eq!(format_uptime(0), "0m");
        assert_eq!(format_uptime(90), "1m");
        assert_eq!(format_uptime(3_600 + 120), "1h 2m");
        assert_eq!(format_uptime(86_400 * 2 + 3_600 * 3 + 60 * 4), "2d 3h 4m");
    }
}
