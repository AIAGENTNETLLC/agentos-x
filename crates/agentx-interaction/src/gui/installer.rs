//! 安装引导 app 数据模型（跨平台·纯状态机·零图形依赖）
//!
//! AgentOS X 从 ISO live 介质启动后，引导用户把系统装进磁盘的全流程状态机。
//! 本批纯 GUI + 数据模型铁律：
//!   - 磁盘列表由调用方传入（真实磁盘枚举后续接线·状态机不关心来源）
//!   - 安装进度由调用方经 ProgressTick 驱动（真实分区/写盘逻辑后续接线）
//!   - 本文件不包含任何真碰磁盘的代码
//!
//! 五步安装流程：
//!   Welcome    → 欢迎页 + 安装语言选择
//!   DiskSelect → 选择目标磁盘（当前启动介质不可选为安装目标）
//!   Confirm    → 安装摘要确认（不可撤销警告）
//!   Progress   → 安装进行中（v1 不可取消·ProgressTick 到 100 自动转 Complete）
//!   Complete   → 安装完成（终态·即将重启进入 firstboot 首次配置）

// ─── 安装步骤枚举 ─────────────────────────────────────────────────────────

/// 安装引导五步流程中的当前步骤。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallerStep {
    /// 欢迎页（含安装语言选择）
    Welcome,
    /// 选择目标磁盘
    DiskSelect,
    /// 摘要确认（最后一个可回退的确认门）
    Confirm,
    /// 安装进行中（不可取消·不响应 NextStep）
    Progress,
    /// 安装完成（终态·不再流转）
    Complete,
}

// ─── 磁盘信息数据模型 ─────────────────────────────────────────────────────

/// 候选安装磁盘信息（由调用方枚举传入·状态机只读展示）。
#[derive(Debug, Clone)]
pub struct DiskInfo {
    /// 磁盘名称（如「NVMe 系统盘」·展示用）
    pub name: String,
    /// 磁盘型号（如「Samsung 980 PRO」）
    pub model: String,
    /// 容量（GB）
    pub size_gb: u32,
    /// 是否为当前启动介质（live ISO 所在盘·不可选为安装目标）
    pub is_live_medium: bool,
}

// ─── 高级选项模型（D-1..D-9·GUI 收集·CLI 桥映射到 product-agentx::InstallOptions）──
//
// GUI 不依赖 product-agentx（装盘后端），故这里用独立镜像模型描述用户在「高级选项」/
// 「自定义分区」页的选择；cli 层在拉起 DiskInstaller 前把本模型映射成
// product_agentx::install_disk::InstallOptions（字段一一对应）。
// 默认全 false / None / Plain = 当前自动布局，行为与旧版一致。

/// swap 方案（GUI 镜像·对应 install_disk::SwapKind）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwapChoice {
    /// 不建 swap（默认）。
    #[default]
    None,
    /// 独立 swap 分区（MiB）。
    Partition(u64),
    /// root 上 swapfile（MiB）。
    File(u64),
}

/// root 承载布局（GUI 镜像·对应 install_disk::RootLayout）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutChoice {
    /// 默认：root 分区直接 ext4。
    #[default]
    Plain,
    /// LVM 卷布局（服务器场景）。
    Lvm,
    /// 软 RAID 阵列（服务器场景）。
    Raid,
}

/// 安装高级选项（D-1..D-9·GUI 收集）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstallerAdvanced {
    /// D-1/D-2：加密本盘（LUKS）。口令在确认页前由专门口令输入页采集（此处只记开关）。
    pub encrypt: bool,
    /// 加密口令（GUI 口令页填入·CLI 桥透传给 cryptsetup stdin）。
    pub passphrase: String,
    /// D-3：自定义分区（true=尊重用户 swap/layout 等选择·false=纯自动）。
    pub custom_partition: bool,
    /// D-4：swap 方案。
    pub swap: SwapChoice,
    /// D-3/D-5：root 承载布局。
    pub layout: LayoutChoice,
    /// D-7：Secure Boot。
    pub secure_boot: bool,
    /// D-8：双系统共存（保留既有 OS·os-prober 探测）。
    pub dual_boot: bool,
    /// D-9：网络/PXE 安装入口（后置·当前桩）。
    pub netboot: bool,
}

// ─── UI 事件（输入层 → 状态机）────────────────────────────────────────────

/// 安装引导接受的输入事件（由 shell/输入层从点击事件转换而来）。
#[derive(Debug, Clone)]
pub enum InstallerEvent {
    /// 「继续 / 开始安装」按钮点击
    NextStep,
    /// 「返回」按钮点击
    PrevStep,
    /// 选择安装语言（Welcome 页语言行点击·越界忽略）
    SelectLanguage(usize),
    /// 选择目标磁盘（DiskSelect 页磁盘卡点击·越界忽略·启动介质拒选）
    SelectDisk(usize),
    /// 安装进度推进（由真实写盘逻辑驱动·仅 Progress 步生效）
    ProgressTick { percent: f32, stage: String },

    // ── D-1..D-9 高级选项（高级/自定义分区页·任意步可设·Progress/Complete 后忽略）──
    /// D-1/D-2：切换加密本盘开关。
    ToggleEncrypt(bool),
    /// 加密口令输入（口令页·CLI 桥透传 cryptsetup stdin）。
    SetPassphrase(String),
    /// D-3：切换自定义分区。
    ToggleCustomPartition(bool),
    /// D-4：设置 swap 方案。
    SetSwap(SwapChoice),
    /// D-3/D-5：设置 root 承载布局（Plain/LVM/RAID）。
    SetLayout(LayoutChoice),
    /// D-7：切换 Secure Boot。
    ToggleSecureBoot(bool),
    /// D-8：切换双系统共存。
    ToggleDualBoot(bool),
    /// D-9：切换网络/PXE 安装入口。
    ToggleNetboot(bool),
}

// ─── 安装引导聚合状态 ─────────────────────────────────────────────────────

/// 安装引导完整状态（UI 每帧消费·事件经 apply 驱动）。
#[derive(Debug, Clone)]
pub struct InstallerState {
    pub step: InstallerStep,
    /// 可选安装语言（v1 内置两项·简体中文 / English）
    pub languages: Vec<String>,
    pub selected_language: usize,
    /// 当前界面语言（由 selected_language 索引映射而来·渲染层文案走 i18n::t）
    pub locale: super::i18n::Locale,
    /// 候选磁盘列表（真实枚举后续接线·状态机不关心来源）
    pub disks: Vec<DiskInfo>,
    pub selected_disk: Option<usize>,
    /// 安装进度（0.0..=100.0·仅 Progress 步有意义）
    pub progress_percent: f32,
    /// 当前安装阶段描述（「正在复制系统文件…」等）
    pub progress_stage: String,
    /// 当前验证错误（无盘前进 / 点选启动介质时填充·供 UI 画红字）
    pub validation_error: Option<String>,
    /// T6 键盘全导航：当前焦点元素（None = 无焦点·需先 Tab）。
    pub focus: Option<InstallerFocus>,
    /// D-1..D-9 高级安装选项（GUI 收集·CLI 桥映射到装盘后端 InstallOptions）。
    pub advanced: InstallerAdvanced,
}

// ─── T6 键盘焦点元素 ──────────────────────────────────────────────────────────

/// 安装引导可获焦的交互元素（Tab 焦点链节点·按阅读顺序）。
///
/// Welcome：语言行（上→下）→ 继续。
/// DiskSelect：磁盘卡（上→下）→ 返回 → 继续。
/// Confirm：返回 → 开始安装。
/// Progress / Complete：无（不可交互）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallerFocus {
    /// 语言行（Welcome·index 对应 languages）。
    LanguageRow(usize),
    /// 磁盘卡（DiskSelect·index 对应 disks）。
    DiskCard(usize),
    /// 「返回」次按钮。
    PrevButton,
    /// 「继续 / 开始安装」主按钮。
    NextButton,
}

impl InstallerState {
    /// 构造初始状态：Welcome 起步·语言内置·未选盘。
    pub fn new(disks: Vec<DiskInfo>) -> Self {
        Self {
            step: InstallerStep::Welcome,
            languages: vec!["简体中文".to_string(), "English".to_string()],
            selected_language: 0,
            locale: super::i18n::Locale::from_language_index(0),
            disks,
            selected_disk: None,
            progress_percent: 0.0,
            progress_stage: String::new(),
            validation_error: None,
            focus: None,
            advanced: InstallerAdvanced::default(),
        }
    }

    /// 当前步骤的焦点链（Tab 顺序·按阅读顺序：选项行/卡 → 返回 → 继续）。
    pub fn focus_order(&self) -> Vec<InstallerFocus> {
        let mut order = Vec::new();
        match self.step {
            InstallerStep::Welcome => {
                for i in 0..self.languages.len() {
                    order.push(InstallerFocus::LanguageRow(i));
                }
                order.push(InstallerFocus::NextButton);
            }
            InstallerStep::DiskSelect => {
                for i in 0..self.disks.len() {
                    order.push(InstallerFocus::DiskCard(i));
                }
                order.push(InstallerFocus::PrevButton);
                order.push(InstallerFocus::NextButton);
            }
            InstallerStep::Confirm => {
                order.push(InstallerFocus::PrevButton);
                order.push(InstallerFocus::NextButton);
            }
            // 安装中 / 完成页不可交互
            InstallerStep::Progress | InstallerStep::Complete => {}
        }
        order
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

    /// 方向键在当前焦点所属选项组（语言行 / 磁盘卡）内上下移动·停在组内。
    /// 焦点不在选项组（在按钮上）时退化为 Tab 切换（上=Shift+Tab·下=Tab）。
    pub fn move_focus_in_group(&mut self, down: bool) {
        match self.focus {
            Some(InstallerFocus::LanguageRow(i)) => {
                let n = self.languages.len();
                if n == 0 { return; }
                let ni = if down { (i + 1) % n } else { (i + n - 1) % n };
                self.focus = Some(InstallerFocus::LanguageRow(ni));
            }
            Some(InstallerFocus::DiskCard(i)) => {
                let n = self.disks.len();
                if n == 0 { return; }
                let ni = if down { (i + 1) % n } else { (i + n - 1) % n };
                self.focus = Some(InstallerFocus::DiskCard(ni));
            }
            _ => self.move_focus(down),
        }
    }

    /// 激活当前焦点元素（回车/空格）：语言行=选语言·磁盘卡=选盘·按钮=继续/返回。
    /// 返回触发的 `InstallerEvent`（供 shell 在 Confirm→Progress 时拉起装盘线程），无则 None。
    pub fn activate_focus(&mut self) -> Option<InstallerEvent> {
        let ev = match self.focus {
            Some(InstallerFocus::LanguageRow(i)) => Some(InstallerEvent::SelectLanguage(i)),
            Some(InstallerFocus::DiskCard(i)) => Some(InstallerEvent::SelectDisk(i)),
            Some(InstallerFocus::PrevButton) => Some(InstallerEvent::PrevStep),
            Some(InstallerFocus::NextButton) => Some(InstallerEvent::NextStep),
            None => None,
        };
        if let Some(ev) = ev.clone() {
            let before = self.step;
            self.apply(ev);
            // 步骤真跳转后焦点失效 → 清空（新步骤需重新 Tab）；
            // 验证被门拦下步骤未变（如未选盘点继续）→ 焦点保留在按钮上。
            if self.step != before {
                self.focus = None;
            }
        }
        ev
    }

    /// 将安装引导输入事件应用到状态机。
    pub fn apply(&mut self, ev: InstallerEvent) {
        match ev {
            InstallerEvent::NextStep => self.apply_next_step(),
            InstallerEvent::PrevStep => self.apply_prev_step(),

            InstallerEvent::SelectLanguage(i) => {
                // 越界忽略；合法选择同步更新 locale（索引 → 真切 Locale）
                if i < self.languages.len() {
                    self.selected_language = i;
                    self.locale = super::i18n::Locale::from_language_index(i);
                }
            }

            InstallerEvent::SelectDisk(i) => self.apply_select_disk(i),

            InstallerEvent::ProgressTick { percent, stage } => {
                // 仅安装进行中生效（其它步骤的迟到 tick 一律丢弃）
                if self.step != InstallerStep::Progress {
                    return;
                }
                self.progress_percent = percent.clamp(0.0, 100.0);
                self.progress_stage = stage;
                // 到 100 自动转入完成页（v1 无单独「收尾」步骤）
                if self.progress_percent >= 100.0 {
                    self.step = InstallerStep::Complete;
                }
            }

            // ── D-1..D-9 高级选项：安装开始（Progress/Complete）后一律忽略（布局已定型）──
            InstallerEvent::ToggleEncrypt(_)
            | InstallerEvent::SetPassphrase(_)
            | InstallerEvent::ToggleCustomPartition(_)
            | InstallerEvent::SetSwap(_)
            | InstallerEvent::SetLayout(_)
            | InstallerEvent::ToggleSecureBoot(_)
            | InstallerEvent::ToggleDualBoot(_)
            | InstallerEvent::ToggleNetboot(_) => self.apply_advanced(ev),
        }
    }

    /// 应用高级选项事件（安装开始后忽略·布局定型不可变）。
    fn apply_advanced(&mut self, ev: InstallerEvent) {
        if matches!(self.step, InstallerStep::Progress | InstallerStep::Complete) {
            return;
        }
        match ev {
            InstallerEvent::ToggleEncrypt(on) => self.advanced.encrypt = on,
            InstallerEvent::SetPassphrase(p) => self.advanced.passphrase = p,
            InstallerEvent::ToggleCustomPartition(on) => self.advanced.custom_partition = on,
            InstallerEvent::SetSwap(s) => self.advanced.swap = s,
            InstallerEvent::SetLayout(l) => self.advanced.layout = l,
            InstallerEvent::ToggleSecureBoot(on) => self.advanced.secure_boot = on,
            InstallerEvent::ToggleDualBoot(on) => self.advanced.dual_boot = on,
            InstallerEvent::ToggleNetboot(on) => self.advanced.netboot = on,
            _ => {}
        }
    }

    /// 「继续」推进：DiskSelect 设验证门；Progress/Complete 不响应。
    fn apply_next_step(&mut self) {
        match self.step {
            InstallerStep::Welcome => {
                self.validation_error = None;
                self.step = InstallerStep::DiskSelect;
            }
            InstallerStep::DiskSelect => {
                // 门：必须已选盘，且所选盘不是当前启动介质。
                // SelectDisk 已拒选启动介质，这里二次防御直改字段的旁路。
                match self.selected_disk {
                    None => {
                        self.validation_error = Some("请先选择一块安装磁盘".to_string());
                    }
                    Some(i) => {
                        let installable =
                            self.disks.get(i).map(|d| !d.is_live_medium).unwrap_or(false);
                        if installable {
                            self.validation_error = None;
                            self.step = InstallerStep::Confirm;
                        } else {
                            self.validation_error = Some("不能安装到当前启动介质".to_string());
                        }
                    }
                }
            }
            InstallerStep::Confirm => {
                self.validation_error = None;
                // 进度从 0 起·后续由 ProgressTick 驱动
                self.progress_percent = 0.0;
                self.step = InstallerStep::Progress;
            }
            // 安装中不可跳步（由 ProgressTick 到 100 自动转 Complete）；完成页是终态
            InstallerStep::Progress | InstallerStep::Complete => {}
        }
    }

    /// 「返回」回退：仅 DiskSelect/Confirm 可回退；Welcome/Progress/Complete 不动。
    fn apply_prev_step(&mut self) {
        match self.step {
            InstallerStep::DiskSelect => {
                self.validation_error = None;
                self.step = InstallerStep::Welcome;
            }
            InstallerStep::Confirm => {
                self.validation_error = None;
                self.step = InstallerStep::DiskSelect;
            }
            InstallerStep::Welcome | InstallerStep::Progress | InstallerStep::Complete => {}
        }
    }

    /// 选盘：越界忽略；启动介质拒选并置错误；合法选择清错误。
    fn apply_select_disk(&mut self, i: usize) {
        // 越界忽略
        let Some(disk) = self.disks.get(i) else { return };
        if disk.is_live_medium {
            // 启动介质不可作为安装目标：不改变已有选中，只提示错误
            self.validation_error = Some("不能安装到当前启动介质".to_string());
        } else {
            self.selected_disk = Some(i);
            self.validation_error = None;
        }
    }
}

// ─── 测试 ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用三块盘：两块可装 + 一块启动介质（index 2）
    fn demo_disks() -> Vec<DiskInfo> {
        vec![
            DiskInfo {
                name: "NVMe 系统盘".into(),
                model: "Samsung 980 PRO".into(),
                size_gb: 512,
                is_live_medium: false,
            },
            DiskInfo {
                name: "SATA SSD".into(),
                model: "Crucial MX500".into(),
                size_gb: 1024,
                is_live_medium: false,
            },
            DiskInfo {
                name: "U盘".into(),
                model: "SanDisk Ultra".into(),
                size_gb: 32,
                is_live_medium: true,
            },
        ]
    }

    #[test]
    fn new_starts_at_welcome_with_builtin_languages() {
        let state = InstallerState::new(demo_disks());
        assert_eq!(state.step, InstallerStep::Welcome);
        assert_eq!(state.languages, vec!["简体中文".to_string(), "English".to_string()]);
        assert_eq!(state.selected_language, 0);
        assert_eq!(state.selected_disk, None);
        assert_eq!(state.progress_percent, 0.0);
        assert!(state.validation_error.is_none());
    }

    /// 全链流转：Welcome → DiskSelect → Confirm → Progress → (tick 100) → Complete
    #[test]
    fn full_flow_reaches_complete() {
        let mut state = InstallerState::new(demo_disks());
        state.apply(InstallerEvent::NextStep);
        assert_eq!(state.step, InstallerStep::DiskSelect);
        state.apply(InstallerEvent::SelectDisk(0));
        state.apply(InstallerEvent::NextStep);
        assert_eq!(state.step, InstallerStep::Confirm);
        state.apply(InstallerEvent::NextStep);
        assert_eq!(state.step, InstallerStep::Progress);
        assert_eq!(state.progress_percent, 0.0, "Confirm→Progress 进度应从 0 起");
        state.apply(InstallerEvent::ProgressTick { percent: 50.0, stage: "正在复制系统文件…".into() });
        assert_eq!(state.step, InstallerStep::Progress);
        assert_eq!(state.progress_stage, "正在复制系统文件…");
        state.apply(InstallerEvent::ProgressTick { percent: 100.0, stage: "安装完成".into() });
        assert_eq!(state.step, InstallerStep::Complete, "进度到 100 应自动转 Complete");
    }

    /// 无盘不能前进：DiskSelect 未选盘 NextStep 被门拦下
    #[test]
    fn diskselect_next_without_selection_blocks() {
        let mut state = InstallerState::new(demo_disks());
        state.apply(InstallerEvent::NextStep); // → DiskSelect
        state.apply(InstallerEvent::NextStep); // 未选盘·应被拦
        assert_eq!(state.step, InstallerStep::DiskSelect);
        assert!(state.validation_error.is_some());
    }

    /// live 盘不可选：点选启动介质置错误且不改变选中
    #[test]
    fn select_live_medium_disk_rejected() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::DiskSelect;
        state.apply(InstallerEvent::SelectDisk(0));
        state.apply(InstallerEvent::SelectDisk(2)); // index 2 = 启动介质
        assert_eq!(state.selected_disk, Some(0), "拒选后选中应保持原盘");
        assert_eq!(state.validation_error.as_deref(), Some("不能安装到当前启动介质"));
    }

    /// 合法选盘清错误
    #[test]
    fn valid_select_clears_validation_error() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::DiskSelect;
        state.apply(InstallerEvent::SelectDisk(2)); // 拒选 → 置错误
        assert!(state.validation_error.is_some());
        state.apply(InstallerEvent::SelectDisk(1)); // 合法选择
        assert_eq!(state.selected_disk, Some(1));
        assert!(state.validation_error.is_none());
    }

    /// 防御旁路：selected_disk 被直改成启动介质时 NextStep 门仍拦
    #[test]
    fn next_step_gate_blocks_live_medium_selection() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::DiskSelect;
        state.selected_disk = Some(2); // 旁路直改成启动介质
        state.apply(InstallerEvent::NextStep);
        assert_eq!(state.step, InstallerStep::DiskSelect);
        assert_eq!(state.validation_error.as_deref(), Some("不能安装到当前启动介质"));
    }

    /// ProgressTick clamp：负值钳到 0 不转步·超 100 钳到 100 并转 Complete
    #[test]
    fn progress_tick_clamps_and_completes_at_100() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::Progress;
        state.apply(InstallerEvent::ProgressTick { percent: -5.0, stage: "准备分区…".into() });
        assert_eq!(state.progress_percent, 0.0);
        assert_eq!(state.step, InstallerStep::Progress);
        state.apply(InstallerEvent::ProgressTick { percent: 150.0, stage: "收尾…".into() });
        assert_eq!(state.progress_percent, 100.0);
        assert_eq!(state.step, InstallerStep::Complete);
    }

    /// ProgressTick 仅 Progress 步生效：其它步骤的迟到 tick 丢弃
    #[test]
    fn progress_tick_ignored_outside_progress_step() {
        let mut state = InstallerState::new(demo_disks());
        state.apply(InstallerEvent::ProgressTick { percent: 80.0, stage: "迟到 tick".into() });
        assert_eq!(state.step, InstallerStep::Welcome);
        assert_eq!(state.progress_percent, 0.0);
        assert!(state.progress_stage.is_empty());
    }

    /// PrevStep 边界：DiskSelect→Welcome、Confirm→DiskSelect；Welcome/Progress/Complete 不动
    #[test]
    fn prev_step_boundaries() {
        let mut state = InstallerState::new(demo_disks());
        state.apply(InstallerEvent::PrevStep);
        assert_eq!(state.step, InstallerStep::Welcome, "Welcome 回退不动");

        state.step = InstallerStep::Confirm;
        state.apply(InstallerEvent::PrevStep);
        assert_eq!(state.step, InstallerStep::DiskSelect);
        state.apply(InstallerEvent::PrevStep);
        assert_eq!(state.step, InstallerStep::Welcome);

        state.step = InstallerStep::Progress;
        state.apply(InstallerEvent::PrevStep);
        assert_eq!(state.step, InstallerStep::Progress, "安装中不可回退");

        state.step = InstallerStep::Complete;
        state.apply(InstallerEvent::PrevStep);
        assert_eq!(state.step, InstallerStep::Complete, "完成页是终态");
    }

    /// 越界忽略：SelectLanguage / SelectDisk 越界都不改状态
    #[test]
    fn out_of_range_selections_ignored() {
        let mut state = InstallerState::new(demo_disks());
        state.apply(InstallerEvent::SelectLanguage(99));
        assert_eq!(state.selected_language, 0);
        // 越界忽略时 locale 不变（仍为默认 zh-CN）
        assert_eq!(state.locale, super::super::i18n::Locale::ZhCn);
        state.apply(InstallerEvent::SelectLanguage(1));
        assert_eq!(state.selected_language, 1, "合法语言切换应生效");
        // 合法切换 English → locale 同步为 En（索引接成真切 Locale）
        assert_eq!(state.locale, super::super::i18n::Locale::En);
        // 切回简体中文 → locale 回 ZhCn
        state.apply(InstallerEvent::SelectLanguage(0));
        assert_eq!(state.locale, super::super::i18n::Locale::ZhCn);

        state.step = InstallerStep::DiskSelect;
        state.apply(InstallerEvent::SelectDisk(99));
        assert_eq!(state.selected_disk, None);
        assert!(state.validation_error.is_none(), "越界忽略不应置错误");
    }

    // ── T6 键盘焦点：焦点链 / 切换 / 激活 / 边界 ─────────────────────────────

    /// Welcome 焦点链：2 语言行 + 继续。
    #[test]
    fn focus_order_welcome() {
        let state = InstallerState::new(demo_disks());
        assert_eq!(
            state.focus_order(),
            vec![
                InstallerFocus::LanguageRow(0),
                InstallerFocus::LanguageRow(1),
                InstallerFocus::NextButton,
            ],
        );
    }

    /// DiskSelect 焦点链：3 磁盘卡 + 返回 + 继续。
    #[test]
    fn focus_order_disk_select() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::DiskSelect;
        let order = state.focus_order();
        assert_eq!(order.len(), 3 + 2);
        assert_eq!(order[0], InstallerFocus::DiskCard(0));
        assert_eq!(order[3], InstallerFocus::PrevButton);
        assert_eq!(order[4], InstallerFocus::NextButton);
    }

    /// Progress/Complete 无焦点元素（不可交互）。
    #[test]
    fn focus_order_empty_when_uninteractive() {
        let mut state = InstallerState::new(demo_disks());
        for step in [InstallerStep::Progress, InstallerStep::Complete] {
            state.step = step;
            assert!(state.focus_order().is_empty());
        }
    }

    /// Tab 正向循环（含末尾回首）。
    #[test]
    fn tab_cycles_welcome_with_wrap() {
        let mut state = InstallerState::new(demo_disks());
        state.move_focus(true);
        assert_eq!(state.focus, Some(InstallerFocus::LanguageRow(0)));
        state.move_focus(true);
        state.move_focus(true);
        assert_eq!(state.focus, Some(InstallerFocus::NextButton));
        state.move_focus(true);
        assert_eq!(state.focus, Some(InstallerFocus::LanguageRow(0)));
    }

    /// Shift+Tab 从无焦点进末项。
    #[test]
    fn shift_tab_starts_at_last() {
        let mut state = InstallerState::new(demo_disks());
        state.move_focus(false);
        assert_eq!(state.focus, Some(InstallerFocus::NextButton));
    }

    /// 方向键在磁盘卡组内上下循环（3 卡）。
    #[test]
    fn arrows_cycle_within_disk_group() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::DiskSelect;
        state.focus = Some(InstallerFocus::DiskCard(2));
        state.move_focus_in_group(true);
        assert_eq!(state.focus, Some(InstallerFocus::DiskCard(0)));
        state.move_focus_in_group(false);
        assert_eq!(state.focus, Some(InstallerFocus::DiskCard(2)));
    }

    /// 激活语言行焦点 = 选语言（焦点保留·不跳步）。
    #[test]
    fn activate_language_row_selects_and_keeps_focus() {
        let mut state = InstallerState::new(demo_disks());
        state.focus = Some(InstallerFocus::LanguageRow(1));
        let ev = state.activate_focus();
        assert!(matches!(ev, Some(InstallerEvent::SelectLanguage(1))));
        assert_eq!(state.selected_language, 1);
        assert_eq!(state.focus, Some(InstallerFocus::LanguageRow(1)), "选项激活后焦点保留");
    }

    /// 激活继续按钮 = 推进步骤（Welcome→DiskSelect·焦点清空）。
    #[test]
    fn activate_next_button_advances_and_clears_focus() {
        let mut state = InstallerState::new(demo_disks());
        state.focus = Some(InstallerFocus::NextButton);
        let ev = state.activate_focus();
        assert!(matches!(ev, Some(InstallerEvent::NextStep)));
        assert_eq!(state.step, InstallerStep::DiskSelect);
        assert!(state.focus.is_none(), "跳步后焦点清空");
    }

    /// 激活磁盘卡 = 选盘（启动介质拒选语义沿用·焦点保留）。
    #[test]
    fn activate_disk_card_selects() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::DiskSelect;
        state.focus = Some(InstallerFocus::DiskCard(1));
        state.activate_focus();
        assert_eq!(state.selected_disk, Some(1));
        // 启动介质（index 2）拒选
        state.focus = Some(InstallerFocus::DiskCard(2));
        state.activate_focus();
        assert_eq!(state.selected_disk, Some(1), "启动介质拒选·保持原选");
    }

    /// Progress/Complete 步焦点清空 + 不可激活。
    #[test]
    fn focus_inert_in_progress() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::Progress;
        state.move_focus(true);
        assert!(state.focus.is_none());
        assert!(state.activate_focus().is_none());
    }

    /// Progress/Complete 不响应 NextStep
    #[test]
    fn next_step_ignored_in_progress_and_complete() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::Progress;
        state.apply(InstallerEvent::NextStep);
        assert_eq!(state.step, InstallerStep::Progress, "Progress 只由 ProgressTick 推进");

        state.step = InstallerStep::Complete;
        state.apply(InstallerEvent::NextStep);
        assert_eq!(state.step, InstallerStep::Complete);
    }

    // ── D-1..D-9 高级选项事件 ────────────────────────────────────────────────

    /// 默认高级选项全关（行为 = 旧自动布局）。
    #[test]
    fn advanced_defaults_off() {
        let state = InstallerState::new(demo_disks());
        assert_eq!(state.advanced, InstallerAdvanced::default());
        assert!(!state.advanced.encrypt);
        assert_eq!(state.advanced.swap, SwapChoice::None);
        assert_eq!(state.advanced.layout, LayoutChoice::Plain);
        assert!(!state.advanced.secure_boot);
        assert!(!state.advanced.dual_boot);
    }

    /// 高级选项各事件正确落字段。
    #[test]
    fn advanced_events_set_fields() {
        let mut state = InstallerState::new(demo_disks());
        state.apply(InstallerEvent::ToggleEncrypt(true));
        state.apply(InstallerEvent::SetPassphrase("pw".into()));
        state.apply(InstallerEvent::ToggleCustomPartition(true));
        state.apply(InstallerEvent::SetSwap(SwapChoice::File(4096)));
        state.apply(InstallerEvent::SetLayout(LayoutChoice::Lvm));
        state.apply(InstallerEvent::ToggleSecureBoot(true));
        state.apply(InstallerEvent::ToggleDualBoot(true));
        state.apply(InstallerEvent::ToggleNetboot(true));
        assert!(state.advanced.encrypt);
        assert_eq!(state.advanced.passphrase, "pw");
        assert!(state.advanced.custom_partition);
        assert_eq!(state.advanced.swap, SwapChoice::File(4096));
        assert_eq!(state.advanced.layout, LayoutChoice::Lvm);
        assert!(state.advanced.secure_boot);
        assert!(state.advanced.dual_boot);
        assert!(state.advanced.netboot);
    }

    /// 安装开始（Progress/Complete）后高级选项不可改（布局定型）。
    #[test]
    fn advanced_locked_after_install_starts() {
        let mut state = InstallerState::new(demo_disks());
        state.apply(InstallerEvent::ToggleEncrypt(true));
        state.step = InstallerStep::Progress;
        state.apply(InstallerEvent::ToggleEncrypt(false));
        assert!(state.advanced.encrypt, "Progress 步后忽略高级选项变更");
        state.step = InstallerStep::Complete;
        state.apply(InstallerEvent::SetLayout(LayoutChoice::Raid));
        assert_eq!(state.advanced.layout, LayoutChoice::Plain, "Complete 步后忽略");
    }

    /// Confirm→Progress 进度归零（即使此前 percent 被污染）
    #[test]
    fn confirm_to_progress_resets_percent() {
        let mut state = InstallerState::new(demo_disks());
        state.step = InstallerStep::Confirm;
        state.selected_disk = Some(0);
        state.progress_percent = 77.0; // 模拟脏值
        state.apply(InstallerEvent::NextStep);
        assert_eq!(state.step, InstallerStep::Progress);
        assert_eq!(state.progress_percent, 0.0);
    }
}
