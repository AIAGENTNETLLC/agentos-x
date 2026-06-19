//! 系统健康一屏数据采集探针（系统只读·Linux only·非 Linux 占位）。
//!
//! T8：OS 内置「系统健康」一屏的后端采集。从 /proc（meminfo/stat/uptime）+ statvfs
//! 采系统资源，从 `EvidenceStore` 取最近动作，组装成 `DashboardSnapshot`（product-agentx
//! 本地结构·不依赖 agentx-interaction 图形 crate·保持依赖方向）。cli 桥把本快照映射成
//! GUI 的 `agentx_interaction::gui::dashboard::DashboardState`（与 InstallProgress 同范式）。
//!
//! 设计纪律：
//!   - 纯文本解析（parse_meminfo / parse_proc_stat_cpu / parse_proc_uptime）是纯函数，
//!     喂样本即可单测，跨平台可测；文件读取与 statvfs 才是平台动作（Linux only·失败容忍）。
//!   - 系统只读探针：只 read，绝不写 /proc / 系统状态；任何读失败 → 对应字段 None（展示「未知」），
//!     绝不 panic、绝不阻塞 GUI。

use crate::evidence::EvidenceStore;

// ─── 快照结构（product-agentx 本地·cli 桥映射成 GUI DashboardState）──────────

/// 系统资源快照（字段语义同 GUI SystemVitals·None = 采集不到）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VitalsSnapshot {
    pub cpu_percent: Option<f32>,
    pub mem_used_bytes: Option<u64>,
    pub mem_total_bytes: Option<u64>,
    pub disk_used_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    pub uptime_secs: Option<u64>,
}

/// 最近动作快照项（来自 EvidenceStore 的展示投影）。
#[derive(Debug, Clone, PartialEq)]
pub struct ActionSnapshot {
    pub kind: String,
    pub description: String,
    pub time_label: String,
}

/// 系统健康一屏完整快照。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DashboardSnapshot {
    pub vitals: VitalsSnapshot,
    pub daemon_running: bool,
    pub identity: Option<String>,
    pub last_reasoning: Option<String>,
    pub recent_actions: Vec<ActionSnapshot>,
}

// ─── /proc 文本解析（纯函数·喂样本可测·不读文件）─────────────────────────

/// 解析 `/proc/meminfo` 文本 → (total_bytes, used_bytes)。
///
/// used = MemTotal - MemAvailable（Linux 推荐口径·比 MemFree 准）。
/// 关键行缺失 → None。`MemTotal` / `MemAvailable` 值单位为 kB（/proc 约定）。
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let mut total_kb: Option<u64> = None;
    let mut avail_kb: Option<u64> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = parse_kb_value(rest);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = parse_kb_value(rest);
        }
    }
    let total = total_kb?;
    let avail = avail_kb?;
    let used = total.saturating_sub(avail);
    Some((total * 1024, used * 1024))
}

/// 从 `   16384000 kB` 这种片段取数字（kB 单位·忽略尾部单位标记）。
fn parse_kb_value(rest: &str) -> Option<u64> {
    rest.split_whitespace().next().and_then(|t| t.parse::<u64>().ok())
}

/// `/proc/stat` 首行 cpu 累计计数（两次采样算占用率）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuSample {
    /// idle + iowait（jiffies）。
    pub idle: u64,
    /// 全字段之和（jiffies）。
    pub total: u64,
}

/// 解析 `/proc/stat` 首行 `cpu  ...` → CpuSample。非 cpu 聚合行 / 格式异常 → None。
///
/// 字段顺序：user nice system idle iowait irq softirq steal ...（单位 jiffies）。
pub fn parse_proc_stat_cpu(text: &str) -> Option<CpuSample> {
    let line = text.lines().next()?;
    let mut it = line.split_whitespace();
    if it.next()? != "cpu" {
        return None;
    }
    let nums: Vec<u64> = it.filter_map(|t| t.parse::<u64>().ok()).collect();
    if nums.len() < 4 {
        return None; // 至少 user nice system idle
    }
    let idle = nums[3];
    let iowait = nums.get(4).copied().unwrap_or(0);
    let total: u64 = nums.iter().sum();
    Some(CpuSample { idle: idle + iowait, total })
}

/// 由两次 `/proc/stat` 采样算 CPU 占用率百分比（0..=100）。
///
/// 公式：100 * (Δtotal - Δidle) / Δtotal。Δtotal == 0（采样间隔过短）→ None。
pub fn cpu_percent_from_samples(prev: CpuSample, cur: CpuSample) -> Option<f32> {
    let d_total = cur.total.saturating_sub(prev.total);
    if d_total == 0 {
        return None;
    }
    let d_idle = cur.idle.saturating_sub(prev.idle);
    let busy = d_total.saturating_sub(d_idle);
    Some((busy as f64 / d_total as f64 * 100.0) as f32)
}

/// 解析 `/proc/uptime` 文本（首列 = 启动以来秒数·浮点）→ 整秒。
pub fn parse_proc_uptime(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse::<f64>().ok().map(|s| s as u64)
}

// ─── 系统采集（Linux only·非 Linux 全 None 占位）──────────────────────────

/// 采集系统资源（CPU/内存/磁盘/uptime）。
///
/// CPU 需两次 /proc/stat 采样：本函数采第一次后短睡 `cpu_sample_ms` 再采第二次算占用率。
/// 任何读失败 → 对应字段 None。非 Linux → 全 None。
#[cfg(target_os = "linux")]
pub fn collect_vitals(cpu_sample_ms: u64, root_mount: &str) -> VitalsSnapshot {
    let mut v = VitalsSnapshot::default();

    // 内存
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
        if let Some((total, used)) = parse_meminfo(&text) {
            v.mem_total_bytes = Some(total);
            v.mem_used_bytes = Some(used);
        }
    }

    // CPU（两次采样）
    if let Some(prev) = std::fs::read_to_string("/proc/stat").ok().and_then(|t| parse_proc_stat_cpu(&t)) {
        std::thread::sleep(std::time::Duration::from_millis(cpu_sample_ms.max(1)));
        if let Some(cur) = std::fs::read_to_string("/proc/stat").ok().and_then(|t| parse_proc_stat_cpu(&t)) {
            v.cpu_percent = cpu_percent_from_samples(prev, cur);
        }
    }

    // uptime
    if let Ok(text) = std::fs::read_to_string("/proc/uptime") {
        v.uptime_secs = parse_proc_uptime(&text);
    }

    // 磁盘（statvfs 根挂载点）
    if let Some((total, used)) = statvfs_disk(root_mount) {
        v.disk_total_bytes = Some(total);
        v.disk_used_bytes = Some(used);
    }

    v
}

/// 非 Linux 占位：全 None（本机短链 check / macOS 不参与交付）。
#[cfg(not(target_os = "linux"))]
pub fn collect_vitals(_cpu_sample_ms: u64, _root_mount: &str) -> VitalsSnapshot {
    VitalsSnapshot::default()
}

/// statvfs 取挂载点磁盘 (total_bytes, used_bytes)。失败 → None。
#[cfg(target_os = "linux")]
fn statvfs_disk(mount: &str) -> Option<(u64, u64)> {
    use std::ffi::CString;
    let path = CString::new(mount).ok()?;
    // SAFETY: statvfs 只读填充栈上 buf；path 为合法 C 串；失败由返回码判定。
    let mut buf: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut buf) };
    if rc != 0 {
        return None;
    }
    let frsize = buf.f_frsize as u64;
    let total = buf.f_blocks as u64 * frsize;
    // 已用 = 总块 - 空闲块（用 f_bfree 含 root 保留·更贴近真实占用）。
    let free = buf.f_bfree as u64 * frsize;
    Some((total, total.saturating_sub(free)))
}

// ─── EvidenceStore 最近动作 ──────────────────────────────────────────────

/// 从 EvidenceStore 取最近 `limit` 条 evidence → ActionSnapshot（最新在前）。
///
/// list_evidence 已按 created_at 倒序；本函数取前 limit 条投影成展示项。
/// 读失败 → 空列表（展示「暂无记录」·不阻塞）。
pub fn collect_recent_actions(store: &EvidenceStore, limit: usize) -> Vec<ActionSnapshot> {
    let evidence = match store.list_evidence() {
        Ok(list) => list,
        Err(_) => return Vec::new(),
    };
    evidence
        .into_iter()
        .take(limit)
        .map(|e| ActionSnapshot {
            kind: format!("{:?}", e.evidence_type),
            description: e.description.clone(),
            // 时间标签：本地无时区库依赖·直接用 UTC 的 HH:MM（chrono 已在 deps）。
            time_label: e.created_at.format("%m-%d %H:%M").to_string(),
        })
        .collect()
}

/// 组装完整快照（vitals + agent 状态 + 最近动作）。
///
/// `daemon_running` / `identity` / `last_reasoning` 由调用方（cli/runtime）提供——
/// 这些状态在 runtime 进程内已知，探针不重复探测进程拓扑。
pub fn collect_snapshot(
    store: &EvidenceStore,
    cpu_sample_ms: u64,
    root_mount: &str,
    daemon_running: bool,
    identity: Option<String>,
    recent_limit: usize,
) -> DashboardSnapshot {
    let vitals = collect_vitals(cpu_sample_ms, root_mount);
    let recent_actions = collect_recent_actions(store, recent_limit);
    // 最近推理 = 最近一条动作的描述（若有）。
    let last_reasoning = recent_actions.first().map(|a| a.description.clone());
    DashboardSnapshot {
        vitals,
        daemon_running,
        identity,
        last_reasoning,
        recent_actions,
    }
}

// ─── 测试（纯解析·跨平台·不依赖 /proc 真文件）────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_meminfo_uses_total_minus_available() {
        let sample = "\
MemTotal:       16384000 kB
MemFree:         1000000 kB
MemAvailable:    8192000 kB
Buffers:          200000 kB
";
        let (total, used) = parse_meminfo(sample).expect("should parse");
        assert_eq!(total, 16_384_000 * 1024);
        assert_eq!(used, (16_384_000 - 8_192_000) * 1024);
    }

    #[test]
    fn parse_meminfo_missing_keys_returns_none() {
        assert!(parse_meminfo("Buffers: 200000 kB\n").is_none());
    }

    #[test]
    fn parse_proc_stat_cpu_sums_fields() {
        let s = parse_proc_stat_cpu("cpu  100 0 50 800 50 0 0 0\ncpu0 ...").unwrap();
        assert_eq!(s.idle, 800 + 50); // idle + iowait
        assert_eq!(s.total, 100 + 0 + 50 + 800 + 50);
    }

    #[test]
    fn parse_proc_stat_cpu_rejects_bad_input() {
        assert!(parse_proc_stat_cpu("intr 12345\n").is_none());
        assert!(parse_proc_stat_cpu("cpu  1 2\n").is_none()); // <4 列
    }

    #[test]
    fn cpu_percent_from_two_samples() {
        let prev = CpuSample { idle: 800, total: 1000 };
        let cur = CpuSample { idle: 820, total: 1100 };
        // Δtotal=100 Δidle=20 busy=80 → 80%
        assert_eq!(cpu_percent_from_samples(prev, cur), Some(80.0));
        assert!(cpu_percent_from_samples(prev, prev).is_none()); // Δtotal=0
    }

    #[test]
    fn parse_uptime_takes_first_float_as_secs() {
        assert_eq!(parse_proc_uptime("12345.67 98765.43\n"), Some(12345));
        assert!(parse_proc_uptime("garbage\n").is_none());
    }

    #[test]
    fn collect_recent_actions_projects_evidence_newest_first() {
        use crate::evidence::{DeliveryEvidence, EvidenceType};
        let dir = std::env::temp_dir().join(format!("agentx-dash-test-{}", uuid::Uuid::new_v4()));
        let store = EvidenceStore::new(dir.clone());
        // 写三条 evidence（created_at 递增·list_evidence 倒序返回）。
        for i in 0..3 {
            let ev = DeliveryEvidence::new(
                EvidenceType::RuntimeStatus,
                "agin-test",
                "0.1.0",
                &format!("heartbeat {i}"),
                serde_json::json!({"i": i}),
            );
            store.save_evidence(&ev).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let actions = collect_recent_actions(&store, 2);
        assert_eq!(actions.len(), 2, "limit=2 应只取最近 2 条");
        assert_eq!(actions[0].description, "heartbeat 2", "最新在前");
        assert_eq!(actions[0].kind, "RuntimeStatus");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_recent_actions_empty_store_is_empty() {
        let dir = std::env::temp_dir().join(format!("agentx-dash-empty-{}", uuid::Uuid::new_v4()));
        let store = EvidenceStore::new(dir);
        assert!(collect_recent_actions(&store, 5).is_empty());
    }
}
